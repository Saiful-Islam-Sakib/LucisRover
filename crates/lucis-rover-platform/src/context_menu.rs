//! Checked shell-menu target preparation and native resource ownership.

use crate::{com::Apartment, shell_path::ItemIdList};
use std::path::PathBuf;
use windows::Win32::{
    Foundation::HWND,
    UI::Shell::{
        BHID_SFViewObject, Common::ITEMIDLIST, IContextMenu, ILFindLastID, IShellFolder,
        IShellItem, SHBindToParent, SHCreateItemFromIDList, SHGetDesktopFolder,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Items(Vec<PathBuf>),
    Background(PathBuf),
}

pub struct ContextMenu {
    menu: IContextMenu,
    _folder: Option<IShellFolder>,
    _item: Option<IShellItem>,
    _identifiers: Vec<ItemIdList>,
    _apartment: Apartment,
}

impl ContextMenu {
    /// Retains thread initialization and identifiers until the menu is released.
    pub fn new(parent: HWND, target: &Target) -> Result<Self, String> {
        let apartment = Apartment::sta()
            .map_err(|error| format!("Couldn't initialize the shell menu: {error}"))?;
        let identifiers = prepare_ids(target)?;
        // SAFETY: All checked, nonempty absolute IDs remain owned on this initialized thread.
        // Relative child IDs borrow those allocations through the retained parent/menu lifetime.
        let (menu, folder, item) = unsafe {
            match target {
                Target::Items(paths) => {
                    let same_parent = paths.iter().all(|path| path.parent() == paths[0].parent());
                    let (folder, children): (IShellFolder, Vec<*const ITEMIDLIST>) = if same_parent
                    {
                        (
                            SHBindToParent(identifiers[0].as_ptr(), None)
                                .map_err(|error| error.message())?,
                            identifiers
                                .iter()
                                .map(|item| ILFindLastID(item.as_ptr()) as *const _)
                                .collect(),
                        )
                    } else {
                        (
                            SHGetDesktopFolder().map_err(|error| error.message())?,
                            identifiers.iter().map(ItemIdList::as_ptr).collect(),
                        )
                    };
                    let menu = folder
                        .GetUIObjectOf(parent, &children, None)
                        .map_err(|error| error.message())?;
                    (menu, Some(folder), None)
                }
                Target::Background(_) => {
                    let item: IShellItem = SHCreateItemFromIDList(identifiers[0].as_ptr())
                        .map_err(|error| error.message())?;
                    let menu = item
                        .BindToHandler(None, &BHID_SFViewObject)
                        .map_err(|error| error.message())?;
                    (menu, None, Some(item))
                }
            }
        };
        Ok(Self {
            menu,
            _folder: folder,
            _item: item,
            _identifiers: identifiers,
            _apartment: apartment,
        })
    }

    pub fn interface(&self) -> &IContextMenu {
        &self.menu
    }
}

fn prepare_ids(target: &Target) -> Result<Vec<ItemIdList>, String> {
    let paths = match target {
        Target::Items(paths) => paths.as_slice(),
        Target::Background(path) => std::slice::from_ref(path),
    };
    if paths.is_empty() {
        return Err("Select something first.".into());
    }
    paths
        .iter()
        .map(|path| {
            ItemIdList::parse(path).map_err(|error| {
                format!(
                    "Couldn't prepare the Windows menu for {}: {error}",
                    path.display()
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
