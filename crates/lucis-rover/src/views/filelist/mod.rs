//! The file list from the approved design: a custom, virtualized Details view (sortable,
//! resizable columns, group headers, optional checkboxes) and icon grids (small/medium/large).
//! Only visible rows are laid out, so folders with 100k+ items stay smooth.

pub(crate) mod view;
pub(crate) use self::entry::{paint_icon, shown_name};
pub(crate) use self::menus::{group_menu, sort_menu, view_menu};
mod context;

mod details;

mod grid;

mod rows;

mod hints;

mod interaction;

pub(crate) mod controller;

pub(crate) mod header;

pub(crate) mod menus;

pub(crate) mod entry;

pub(crate) mod geometry;

pub(crate) mod layout;
