use crate::{app::App, ui::repaint::wake};
use std::collections::HashSet;

impl App {
    fn visible_network_servers(&self) -> HashSet<String> {
        self.visible_sides()
            .filter_map(|side| self.pane(side).current())
            .filter_map(lucis_rover_core::path::server_of)
            .map(str::to_lowercase)
            .collect()
    }

    pub(super) fn load_shares(&mut self, server: String) {
        let targets = self.visible_network_servers();
        self.network.keep_share_targets(&targets);
        if !targets.contains(&server.to_lowercase()) {
            self.network.invalidate_server(&server);
            return;
        }
        if let Err(error) = self.network.load_shares(server, &wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn scan_network(&mut self) {
        if let Err(error) = self.network.scan(&wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn poll_network_reads(&mut self) -> Vec<String> {
        let targets = self.visible_network_servers();
        self.network.keep_share_targets(&targets);
        self.network.poll_reads()
    }

    pub(crate) fn resume_network_reads(&mut self) {
        let (discovery, servers) = self.network.resume_reads();
        if discovery {
            self.scan_network();
        }
        for server in servers {
            self.load_shares(server);
        }
    }
}
