//! Typed worker replies and frame-time result routing.

use super::App;

pub(crate) enum Msg {
    Network(crate::network_ui::NetMsg),
    /// A plugin action finished.
    PluginDone(Box<crate::plugins_ui::PluginDone>),
}

impl App {
    // ---- per-frame work ---------------------------------------------------------

    pub(super) fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::PluginDone(d) => self.plugin_done(*d),
                Msg::Network(m) => self.network_msg(m),
            }
        }
    }
}
