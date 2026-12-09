//! Application facade for window-owned state and responsibility-based coordination.

mod bootstrap;
mod components;
mod dispatch;
mod frame;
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

pub use state::App;
pub(crate) use state::{NOTICE_TIME, Navigation, Side, Tab};
