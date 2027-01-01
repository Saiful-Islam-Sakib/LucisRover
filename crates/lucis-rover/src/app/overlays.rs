//! One typed registration owns each overlay's global-key policy and rendering position.

use super::App;
use crate::ui::overlays::{Keyboard, Registry, Slot};
use eframe::egui;

macro_rules! overlay_registry {
    ($($id:ident: $keyboard:expr => $show:expr),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum OverlayId {
            $($id),+
        }

        const OVERLAYS: Registry<App, OverlayId> = Registry::new(&[
            $(Slot {
                id: OverlayId::$id,
                keyboard: $keyboard,
                show: $show,
            }),+
        ]);
    };
}

fn dialog(open: bool) -> Option<Keyboard> {
    open.then_some(Keyboard::Dialog)
}

overlay_registry! {
    Activity: |_| None => Some(App::activity_panel),
    Bookmark: |_| None => Some(App::bookmark_popup),
    Settings: |_| None => Some(App::settings_window),
    Storage: |_| None => Some(App::storage_window),
    DriveHealth: |_| None => Some(App::drive_health_window),
    Network: |app| dialog(app.features.network.modal_open()) => Some(App::network_dialogs),
    Cloud: |app| dialog(app.features.cloud.modal_open()) => Some(App::cloud_dialogs),
    Plugins: |app| dialog(app.features.plugins.modal_open()) => Some(App::plugin_dialogs),
    BatchRename: |app| dialog(app.features.batch.is_some()) => Some(App::batch_rename_window),
    Duplicates: |app| dialog(app.features.dups.is_some()) => Some(App::dups_window),
    DiskUsage: |_| None => Some(App::disk_usage_window),
    FolderCompare: |app| dialog(app.features.compare.as_ref().is_some_and(|state| state.window)) => Some(App::compare_window),
    FileCompare: |_| None => Some(App::file_diff_window),
    Checksums: |_| None => Some(App::checksums_window),
    RecycleBin: |app| dialog(app.features.recycle_bin.confirm.is_some()) => Some(App::recycle_bin_dialogs),
    Pack: |app| dialog(app.features.pack.is_some()) => Some(App::pack_dialog),
    SearchFolder: |app| dialog(app.features.search_folders.dialog.is_some()) => Some(App::search_folder_dialog),
    GroupRename: |app| dialog(app.presentation.group_rename.is_some()) => Some(App::group_rename_dialog),
    Properties: |_| None => Some(App::props_window),
    Tags: |app| dialog(app.presentation.tag_editor.is_some()) => Some(App::tag_editor_window),
    Workspace: |app| dialog(app.presentation.ws_dialog.is_some()) => Some(App::ws_dialog_window),
    Preview: |_| None => Some(App::preview_window),
    Archive: |_| None => Some(App::archive_window),
    Palette: |app| app.presentation.palette.is_some().then_some(Keyboard::Palette) => Some(App::palette_window),
    Operations: |app| dialog(app.features.ops.modal_open()) => Some(App::ops_dialogs),
    ShortcutCapture: |app| dialog(app.presentation.shortcut_edit.capturing.is_some()) => None,
    Terminal: |app| (app.features.term_open && app.features.term_focused).then_some(Keyboard::Terminal) => None,
}

impl App {
    pub(crate) fn terminal_keyboard_allowed(&self) -> bool {
        matches!(
            OVERLAYS.keyboard_owner(self),
            None | Some((_, Keyboard::Terminal))
        )
    }

    /// Whether a dialog, Settings, the command palette or the bookmark editor is open: these
    /// stay in the window that opened them until they close.
    pub(super) fn dialogs_open(&self) -> bool {
        self.presentation.settings_open
            || self.presentation.bm_popup.is_some()
            || matches!(
                OVERLAYS.keyboard_owner(self),
                Some((_, Keyboard::Dialog | Keyboard::Palette))
            )
    }

    pub(super) fn overlay_keys(&mut self, ctx: &egui::Context) {
        match OVERLAYS.keyboard_owner(self) {
            Some((_, Keyboard::Dialog | Keyboard::Terminal)) => {}
            Some((_, Keyboard::Palette)) => self.palette_keys(ctx),
            None => self.handle_keys(ctx),
        }
    }

    pub(super) fn show_overlays(&mut self, ctx: &egui::Context) {
        OVERLAYS.show(self, ctx);
    }
}
