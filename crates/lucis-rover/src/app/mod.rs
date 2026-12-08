//! Application facade for window-owned state and responsibility-based coordination.

mod bootstrap;
mod dispatch;
mod frame;
mod keyboard;
mod launches;
mod layout;
mod lifecycle;
mod messages;
mod navigation;
mod overlays;
mod persistence;
mod preferences;
mod shell;
mod state;
mod tabs;

pub(crate) use messages::Msg;
pub use state::App;
pub(crate) use state::{NOTICE_TIME, Side, Tab};
