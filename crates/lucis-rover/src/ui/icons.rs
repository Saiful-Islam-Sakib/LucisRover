//! Texture projection for the bounded, renderer-independent shell image loader.

use std::{cell::RefCell, collections::HashMap, path::Path};

use eframe::egui::{self, TextureHandle, TextureId, TextureOptions};
use lucis_rover_core::entry::Entry;

use crate::services::{
    icon_loader::{Key, Loader, Ticket},
    listing_changes::PaneListing,
    operation_changes::Changes,
};

/// Extensions whose icon is embedded in or specific to each file.
const PER_FILE: &[&str] = &[
    "exe",
    "ico",
    "lnk",
    "url",
    "cur",
    "ani",
    "scr",
    "msc",
    "appref-ms",
    "cpl",
];

struct Texture {
    ticket: Ticket,
    handle: TextureHandle,
}

#[derive(Default)]
pub(crate) struct Icons {
    textures: HashMap<Key, Texture>,
    wanted: RefCell<Vec<Key>>,
    loader: Loader,
}

impl Icons {
    /// The texture for `e`, or `None` to paint the built-in fallback. `thumb` is the requested
    /// thumbnail edge in physical pixels (0 for a plain icon).
    pub fn texture(&self, e: &Entry, thumb: u32) -> Option<TextureId> {
        if e.is_dir {
            return None;
        }
        let key = if thumb > 0 {
            Key::Thumb(e.path.clone(), thumb)
        } else if PER_FILE.contains(&e.extension.as_str()) {
            Key::File(e.path.clone())
        } else {
            Key::Ext(e.extension.clone())
        };
        if let Some(texture) = self.request(key) {
            Some(texture)
        } else if thumb > 0 {
            self.texture(e, 0)
        } else {
            None
        }
    }

    /// The shell's image for any path (a drive, a special folder) at `size` physical pixels.
    pub fn path_image(&self, path: &Path, size: u32) -> Option<TextureId> {
        self.request(Key::Thumb(path.to_path_buf(), size))
    }

    fn request(&self, key: Key) -> Option<TextureId> {
        if let Some(texture) = self.textures.get(&key)
            && self.loader.is_current(&key, &texture.ticket)
        {
            return Some(texture.handle.id());
        }
        if !self.loader.contains(&key) {
            self.wanted.borrow_mut().push(key);
        }
        None
    }

    /// Icons are still requested, queued or loading.
    pub fn busy(&self) -> bool {
        self.loader.busy() || !self.wanted.borrow().is_empty()
    }

    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<String> {
        self.update(std::iter::empty(), ctx)
    }

    pub fn flush(&mut self, ctx: &egui::Context) -> Vec<String> {
        let wanted = std::mem::take(self.wanted.get_mut());
        self.update(wanted, ctx)
    }

    fn update(
        &mut self,
        wanted: impl IntoIterator<Item = Key>,
        ctx: &egui::Context,
    ) -> Vec<String> {
        let update = self.loader.update(wanted, &super::repaint::wake(ctx));
        self.prune();
        for loaded in update.images {
            if self.loader.is_current(&loaded.key, &loaded.ticket) {
                self.textures.insert(
                    loaded.key.clone(),
                    Texture {
                        ticket: loaded.ticket,
                        handle: ctx.load_texture(
                            format!("icon:{:?}", loaded.key),
                            super::images::color_image(loaded.image),
                            TextureOptions::LINEAR,
                        ),
                    },
                );
            }
        }
        update.errors
    }

    pub fn observe<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) {
        self.loader.observe(panes);
        self.prune();
    }

    pub fn forget_files(&mut self, dir: &Path) {
        let mut changes = Changes::default();
        changes.include(dir);
        self.invalidate_related(&changes);
    }

    pub fn clear(&mut self) {
        self.loader.clear();
        self.wanted.get_mut().clear();
        self.prune();
    }

    pub fn invalidate_related(&mut self, changes: &Changes) {
        self.loader.invalidate_related(changes);
        self.wanted.get_mut().clear();
        self.prune();
    }

    fn prune(&mut self) {
        self.textures
            .retain(|key, texture| self.loader.is_current(key, &texture.ticket));
    }
}
