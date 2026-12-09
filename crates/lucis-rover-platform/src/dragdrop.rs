//! Native pointer sampling and synchronous OLE drag transport.

use crate::shell_path::ItemIdList;
use std::path::PathBuf;
use windows::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ScreenToClient,
    System::{
        Com::IDataObject,
        Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE},
    },
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT},
        Shell::{
            BHID_DataObject, Common::ITEMIDLIST, IShellItemArray,
            SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
        },
        WindowsAndMessaging::{GA_ROOT, GetAncestor, GetCursorPos, WindowFromPoint},
    },
};

pub struct DragPointer {
    pub x: i32,
    pub y: i32,
    pub ctrl: bool,
    pub shift: bool,
}

pub fn external_drag_pointer(hwnd: HWND) -> Option<DragPointer> {
    let mut pt = POINT::default();
    // SAFETY: The borrowed window and writable point remain live for synchronous queries.
    // Virtual-key queries take scalar codes and return scalar state.
    unsafe {
        if hwnd.0.is_null()
            || GetCursorPos(&mut pt).is_err()
            || !ScreenToClient(hwnd, &mut pt).as_bool()
        {
            return None;
        }
        let down = |vk: u16| GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0;
        Some(DragPointer {
            x: pt.x,
            y: pt.y,
            ctrl: down(VK_CONTROL.0),
            shift: down(VK_SHIFT.0),
        })
    }
}

pub fn window_under_cursor(hwnd: HWND) -> bool {
    // SAFETY: The point output remains live and the window queries do not transfer ownership.
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return true;
        }
        let root = GetAncestor(WindowFromPoint(pt), GA_ROOT);
        root == hwnd
    }
}

struct DragItems {
    items: IShellItemArray,
    // Keep original allocations until the array and drag data have been released.
    _pidls: Vec<ItemIdList>,
}

fn prepare_items(paths: &[PathBuf]) -> Result<DragItems, String> {
    // SAFETY: Input strings and owned PIDLs remain live through parsing/array creation.
    // The returned array and original PIDLs retain their lifetime/drop order together.
    unsafe {
        let mut pidls = Vec::new();
        for p in paths {
            let pidl = ItemIdList::parse(p)
                .map_err(|error| format!("Can't drag \"{}\": {error}", p.display()))?;
            pidls.push(pidl);
        }
        let ptrs: Vec<*const ITEMIDLIST> = pidls.iter().map(ItemIdList::as_ptr).collect();
        let items: IShellItemArray =
            SHCreateShellItemArrayFromIDLists(&ptrs).map_err(|e| e.message())?;
        Ok(DragItems {
            items,
            _pidls: pidls,
        })
    }
}

/// Call on the owner's OLE-initialized UI thread. Blocks until the native drag ends.
pub fn drag_out(hwnd: HWND, paths: &[PathBuf]) -> Result<DROPEFFECT, String> {
    let prepared = prepare_items(paths)?;
    // SAFETY: These owned interfaces stay on the OLE-initialized caller thread; the
    // data/array/PIDL drop order and borrowed owner remain live through the native drag.
    unsafe {
        let data: IDataObject = prepared
            .items
            .BindToHandler(None, &BHID_DataObject)
            .map_err(|e| e.message())?;
        SHDoDragDrop(
            Some(hwnd),
            &data,
            None,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
        )
        .map_err(|e| format!("Drag and drop failed: {}", e.message()))
    }
}

#[cfg(test)]
mod tests;
