//! Application facade for window-owned state and responsibility-based coordination.

mod admission;
mod bootstrap;
mod components;
mod dispatch;
mod folder_sizes;
mod frame;
mod instance;
mod keyboard;
mod launches;
mod layout;
mod lifecycle;
mod navigation;
mod overlays;
mod persistence;
mod preferences;
mod shell;
mod shutdown;
mod state;
mod tabs;
mod windows;
mod work;

pub(crate) use admission::Mutation;
pub use state::App;
pub(crate) use state::{NOTICE_TIME, Navigation, Side, Tab, WindowNav};
