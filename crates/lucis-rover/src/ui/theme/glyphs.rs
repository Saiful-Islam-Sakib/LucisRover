//! Glyph catalogue, menu-label icons and glyph artwork.

use crate::fonts;
use egui::{Align2, Color32, FontId, Pos2, Rect, Ui, Vec2};

/// Segoe MDL2 Assets code points (the full set the design uses; some are for upcoming views).
#[allow(dead_code)]
pub mod glyph {
    pub const BACK: char = '\u{E72B}';
    pub const FORWARD: char = '\u{E72A}';
    pub const UP: char = '\u{E74A}';
    pub const REFRESH: char = '\u{E72C}';
    pub const HOME: char = '\u{E80F}';
    pub const CHEVRON_RIGHT: char = '\u{E76C}';
    pub const CHEVRON_DOWN: char = '\u{E70D}';
    pub const CHEVRON_UP: char = '\u{E70E}';
    pub const CHEVRON_LEFT: char = '\u{E76B}';
    pub const DOWN: char = '\u{E74B}';
    pub const UNDO: char = '\u{E7A7}';
    pub const COMMANDS: char = '\u{E945}';
    pub const SEARCH_CONTENT: char = '\u{E71E}';
    pub const SEARCH: char = '\u{E721}';
    pub const ADD: char = '\u{E710}';
    pub const CLOSE: char = '\u{E8BB}';
    pub const PAUSE: char = '\u{E769}';
    pub const PLAY: char = '\u{E768}';
    pub const SAVE: char = '\u{E74E}';
    pub const STOP: char = '\u{E71A}';
    pub const CLEAR: char = '\u{E894}';
    pub const CALENDAR: char = '\u{E787}';
    pub const PREVIOUS: char = '\u{E892}';
    pub const NEXT: char = '\u{E893}';
    pub const ZOOM_IN: char = '\u{E8A3}';
    pub const FOLDER_OPEN: char = '\u{E838}';
    pub const UNLOCK: char = '\u{E785}';
    pub const LOCK: char = '\u{E72E}';
    pub const CONNECT: char = '\u{E703}';
    pub const POWER: char = '\u{E7E8}';
    pub const RESIZE: char = '\u{E740}';
    pub const REMOVE: char = '\u{E738}';
    pub const CUT: char = '\u{E8C6}';
    pub const COPY: char = '\u{E8C8}';
    pub const PASTE: char = '\u{E77F}';
    pub const RENAME: char = '\u{E8AC}';
    pub const DELETE: char = '\u{E74D}';
    pub const TERMINAL: char = '\u{E756}';
    pub const SORT: char = '\u{E8CB}';
    pub const VIEW: char = '\u{E8A9}';
    pub const PANE: char = '\u{E8A0}';
    pub const MORE: char = '\u{E712}';
    pub const HISTORY: char = '\u{E81C}';
    pub const STAR: char = '\u{E734}';
    pub const STAR_FILLED: char = '\u{E735}';
    pub const DESKTOP: char = '\u{E7F4}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const DOCUMENT: char = '\u{E8A5}';
    pub const PICTURE: char = '\u{EB9F}';
    pub const MUSIC: char = '\u{E8D6}';
    pub const VIDEO: char = '\u{E714}';
    pub const DRIVE: char = '\u{EDA2}';
    pub const NETWORK: char = '\u{E968}';
    pub const USB: char = '\u{E88E}';
    pub const DISC: char = '\u{E958}';
    pub const SETTINGS: char = '\u{E713}';
    pub const CHECK: char = '\u{E73E}';
    pub const TAG: char = '\u{E8EC}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const FOLDER_FILL: char = '\u{E8D5}';
    pub const LIBRARY: char = '\u{E8F1}';
    pub const NEW_FOLDER: char = '\u{E8F4}';
    pub const LINUX: char = '\u{E756}';
    pub const PC: char = '\u{E7F8}';
    pub const EJECT: char = '\u{F847}';
    pub const SPLIT: char = '\u{E8A1}';
    pub const WARNING: char = '\u{E7BA}';
    pub const SHIELD: char = '\u{EA18}';
    pub const INFO: char = '\u{E946}';
    pub const LIST: char = '\u{E8FD}';
    pub const GRID: char = '\u{F0E2}';
    pub const COLUMNS: char = '\u{E89A}';
    pub const SHARE: char = '\u{E72D}';
    pub const ZIP: char = '\u{F012}';
    pub const STORAGE: char = '\u{EDA2}';
    pub const FILTER: char = '\u{E71C}';
    pub const PIN: char = '\u{E718}';
    pub const UNPIN: char = '\u{E77A}';
    pub const FREQUENT: char = '\u{E8D0}';
    pub const SELECT_ALL: char = '\u{E8B3}';
    pub const OPEN: char = '\u{E8E5}';
    pub const PROPERTIES: char = '\u{E946}';
    pub const SERVER: char = '\u{E977}';
    pub const GLOBE: char = '\u{E774}';
    pub const MAP_DRIVE: char = '\u{E8CE}';
    pub const DISCONNECT: char = '\u{E8CD}';
    pub const SIGN_IN: char = '\u{E8D7}';
    pub const COMPARE: char = '\u{E8AB}';
    pub const SYNC: char = '\u{E895}';
    pub const SWAP: char = '\u{E8AB}';
    pub const CLOUD: char = '\u{E753}';
    pub const PLUGIN: char = '\u{EA86}';
    pub const CODE: char = '\u{E943}';
}

// ---- painting helpers -----------------------------------------------------------------

/// The icon shown next to a context-menu command, chosen by its label.
pub fn menu_glyph(label: &str) -> Option<char> {
    let l = label
        .trim_start_matches(['⏏', '⟳', ' '])
        .to_ascii_lowercase();
    let starts = |p: &str| l.starts_with(p);
    Some(match () {
        _ if starts("open terminal") => glyph::TERMINAL,
        _ if starts("checksums") => glyph::SHIELD,
        _ if starts("save search") => glyph::SEARCH,
        _ if starts("add to basket") => glyph::DOWNLOAD,
        _ if starts("copy basket") => glyph::COPY,
        _ if starts("move basket") => glyph::CUT,
        _ if l == "tags" || starts("new tag") || starts("show tagged") => glyph::TAG,
        _ if starts("open in new tab") || starts("new tab") => glyph::ADD,
        _ if starts("open in other pane") || starts("other pane") => glyph::SPLIT,
        _ if starts("open containing") || starts("show in windows explorer") => glyph::FOLDER,
        _ if starts("open") => glyph::OPEN,
        _ if starts("browse zip") || starts("extract") || starts("compress") => glyph::ZIP,
        _ if starts("bookmark") || starts("add bookmark") || starts("edit bookmark") => glyph::STAR,
        _ if starts("pin") => glyph::PIN,
        _ if starts("unpin") || starts("remove") => glyph::UNPIN,
        _ if starts("mount") => glyph::DISC,
        _ if starts("eject") => glyph::EJECT,
        _ if starts("copy path") || starts("create link") || starts("paste as link") => '\u{E71B}',
        _ if starts("move to recycle") || starts("delete") => glyph::DELETE,
        _ if starts("move to other") => '\u{E8DE}',
        _ if starts("move up") || l == "up" || starts("go back") => glyph::UP,
        _ if starts("move down") => '\u{E74B}',
        _ if starts("compare") => glyph::COMPARE,
        _ if starts("sync") => glyph::SYNC,
        _ if starts("copy") || starts("duplicate") || starts("find duplicate") => glyph::COPY,
        _ if starts("cut") => glyph::CUT,
        _ if starts("paste") => glyph::PASTE,
        _ if starts("rename") || starts("batch rename") || starts("edit") => glyph::RENAME,
        _ if starts("undo") => '\u{E7A7}',
        _ if starts("new folder") => glyph::NEW_FOLDER,
        _ if starts("select all") => glyph::SELECT_ALL,
        _ if starts("refresh") || starts("rescan") || starts("retry") || starts("try again") => {
            glyph::REFRESH
        }
        _ if starts("properties") || starts("windows properties") => glyph::PROPERTIES,
        _ if starts("show more") => '\u{E8A7}',
        _ if l == "more" => glyph::MORE,
        _ if l == "view" => glyph::VIEW,
        _ if starts("sort") => glyph::SORT,
        _ if starts("group") => glyph::LIST,
        _ if starts("clear") => '\u{E894}',
        _ if starts("close") => glyph::CLOSE,
        _ if starts("map network") => glyph::MAP_DRIVE,
        _ if starts("disconnect") => glyph::DISCONNECT,
        _ if starts("sign in") || starts("connect") => glyph::SIGN_IN,
        _ if starts("add network") || starts("save as network") => glyph::NETWORK,
        _ if starts("add cloud") => glyph::CLOUD,
        _ if l == "cancel" => glyph::CLOSE,
        _ if starts("save search") || starts("search") => glyph::SEARCH,
        _ if starts("storage") => glyph::STORAGE,
        _ if starts("settings") => glyph::SETTINGS,
        _ if starts("details pane") => glyph::PANE,
        _ if starts("go to") || starts("command palette") => '\u{E8A7}',
        _ if starts("expand") => glyph::CHEVRON_DOWN,
        _ if starts("collapse") => glyph::CHEVRON_UP,
        _ => return None,
    })
}

/// A context-menu label with its icon in a fixed gutter, so labels line up with or without one.
pub fn mi<'a>(label: impl Into<String>) -> egui::Atoms<'a> {
    let label: String = label.into();
    let g = menu_glyph(&label);
    let icon = egui::Atom::paint(Vec2::splat(16.0), move |ui, a| {
        if let Some(g) = g {
            paint_glyph(ui, a.rect.center(), g, 14.0, a.fallback_text_color);
        }
    });
    egui::IntoAtoms::into_atoms((icon, label))
}

/// A context-menu label with a chosen icon (plugin actions bring their own).
pub fn mi_glyph<'a>(label: impl Into<String>, g: char) -> egui::Atoms<'a> {
    let label: String = label.into();
    let icon = egui::Atom::paint(Vec2::splat(16.0), move |ui, a| {
        paint_glyph(ui, a.rect.center(), g, 14.0, a.fallback_text_color);
    });
    egui::IntoAtoms::into_atoms((icon, label))
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, fonts::icons())
}

pub fn paint_glyph(ui: &Ui, center: Pos2, g: char, size: f32, color: Color32) {
    if g == glyph::FOLDER_FILL {
        paint_folder_glyph(ui, center, size, color);
        return;
    }
    ui.painter()
        .text(center, Align2::CENTER_CENTER, g, icon_font(size), color);
}

/// A filled folder drawn as shapes: the font's folder glyph is too narrow at small sizes.
pub(super) fn paint_folder_glyph(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    let w = size * 1.1;
    let h = w * 0.78;
    let r = Rect::from_center_size(center, Vec2::new(w, h));
    let rad = (w * 0.1).clamp(1.5, 3.0);
    let k = |c: u8| (c as f32 * 0.75) as u8;
    let back = Color32::from_rgb(k(color.r()), k(color.g()), k(color.b()));
    let tab = Rect::from_min_size(r.min, Vec2::new(w * 0.42, h * 0.3));
    ui.painter().rect_filled(tab, rad, back);
    let body_back = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.12), r.max);
    ui.painter().rect_filled(body_back, rad, back);
    let front = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.26), r.max);
    ui.painter().rect_filled(front, rad, color);
}
