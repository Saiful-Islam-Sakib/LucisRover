//! Cross-feature mutation policy; owners still guard their own accepted request lifetime.

use super::{App, work::WorkStatus};

#[derive(Clone, Copy)]
pub(crate) enum Mutation {
    FileOperation,
    History,
    ComparisonSave,
    Properties,
    Storage,
    Network,
    Plugin,
    Components,
    CloudConfiguration,
    ProgramClose,
    ArchiveOpen,
}

impl App {
    pub(crate) fn mutation_reason(&self, action: Mutation) -> Option<&'static str> {
        let reason = match action {
            Mutation::Components if self.services.components.installing() => {
                Some("Wait for the accepted component installation to finish.")
            }
            Mutation::History => self.features.ops.history_block_reason(),
            Mutation::FileOperation
            | Mutation::Properties
            | Mutation::Storage
            | Mutation::Network
            | Mutation::Plugin
            | Mutation::Components
            | Mutation::CloudConfiguration => self.features.ops.mutation_block_reason(),
            _ => None,
        };
        reason.or_else(|| self.work_status().conflict_reason(action))
    }
}

impl WorkStatus {
    pub(crate) fn conflict_reason(&self, action: Mutation) -> Option<&'static str> {
        match action {
            Mutation::FileOperation => [
                (self.properties, "Wait for the Properties change to finish before starting another file operation."),
                (self.storage_changes, "Wait for the storage change to finish before starting another file operation."),
                (self.network_connection, "Wait for the network connection request to finish before starting another file operation."),
                (self.plugin_action, "Wait for the plugin action to finish before starting another file operation."),
                (self.component_installation, "Wait for component installation to finish before starting another file operation."),
                (self.cloud_configuration, "Wait for the cloud configuration request to finish before starting another file operation."),
            ].into_iter().find_map(|(busy, reason)| busy.then_some(reason)),
            Mutation::History => [
                (self.properties, "Wait for the Properties change to finish before Undo or Redo."),
                (self.storage_changes, "Wait for the storage change to finish before Undo or Redo."),
                (self.network_connection, "Wait for the network connection request to finish before Undo or Redo."),
                (self.plugin_action, "Wait for the plugin action to finish before Undo or Redo."),
                (self.component_installation, "Wait for component installation to finish before Undo or Redo."),
                (self.cloud_configuration, "Wait for the cloud configuration request to finish before Undo or Redo."),
            ].into_iter().find_map(|(busy, reason)| busy.then_some(reason)),
            Mutation::ComparisonSave => (
                self.properties || self.storage_changes || self.network_connection
                    || self.plugin_action || self.component_installation || self.cloud_configuration
            ).then_some("Wait for Properties and storage changes to finish before saving this comparison."),
            Mutation::Properties => (
                self.operations || self.saving || self.storage_changes || self.network_connection
                    || self.plugin_action || self.component_installation || self.cloud_configuration
            ).then_some("Wait for current file operations, saves, storage/network/cloud requests, plugin actions and component installations to finish before changing Properties."),
            Mutation::Storage => (
                self.operations || self.properties || self.saving || self.archive
                    || self.network_connection || self.plugin_action || self.component_installation
                    || self.cloud_configuration
            ).then_some("Wait for file operations, Properties changes, saves, archive opens, network/cloud requests, plugin actions and component installations before a storage action."),
            Mutation::Network => (
                self.operations || self.properties || self.saving || self.storage
                    || self.archive || self.plugin_action || self.component_installation
                    || self.cloud_configuration
            ).then_some("Wait for file operations, Properties changes, saves, storage/cloud requests, archive opens, plugin actions and component installations before changing a network connection."),
            Mutation::Plugin => (
                self.operations || self.properties || self.saving || self.storage_changes
                    || self.network_connection || self.archive || self.component_installation
                    || self.cloud_configuration
            ).then_some("Wait for file operations, Properties changes, saves, storage/network/cloud requests, archive opens and component installations before starting a plugin action."),
            Mutation::Components => (
                self.operations || self.properties || self.saving || self.storage_changes
                    || self.network_connection || self.archive || self.plugin_action
                    || self.cloud_configuration
            ).then_some("Wait for file operations, Properties changes, saves, storage/network/cloud requests, archive opens and plugin actions before installing components."),
            Mutation::CloudConfiguration => {
                if self.operations || self.properties || self.saving || self.storage_changes
                    || self.network_connection || self.archive || self.plugin_action
                {
                    Some("Wait for file operations, Properties changes, saves, storage/network requests, archive opens and plugin actions before changing cloud configuration.")
                } else {
                    self.component_installation.then_some(
                        "Wait for component installation before changing cloud configuration.",
                    )
                }
            }
            Mutation::ProgramClose => (
                self.properties || self.storage || self.network_connection || self.plugin_action
                    || self.component_installation || self.cloud_configuration || self.saving
                    || self.administrator_health || self.app_update
            ).then_some("Wait for other accepted changes before closing Windows programs."),
            Mutation::ArchiveOpen => (
                self.network_connection || self.plugin_action || self.component_installation
                    || self.cloud_configuration
            ).then_some("Wait for network/cloud requests, plugin actions and component installations to finish before opening an archive file."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_storage_waits_for_network_changes_but_not_file_work() {
        let mut work = WorkStatus {
            storage: true,
            ..Default::default()
        };
        assert!(work.conflict_reason(Mutation::Network).is_some());
        assert!(work.conflict_reason(Mutation::ProgramClose).is_some());
        for action in [
            Mutation::FileOperation,
            Mutation::History,
            Mutation::ComparisonSave,
            Mutation::Properties,
        ] {
            assert!(work.conflict_reason(action).is_none());
        }
        work.storage_changes = true;
        assert!(work.conflict_reason(Mutation::FileOperation).is_some());
        assert!(work.conflict_reason(Mutation::History).is_some());
        assert!(work.conflict_reason(Mutation::ComparisonSave).is_some());
    }

    #[test]
    fn file_work_remains_concurrent_while_metadata_and_external_mutations_wait() {
        let work = WorkStatus {
            operations: true,
            transfers: true,
            cloud_mounts: true,
            ..Default::default()
        };
        assert!(work.conflict_reason(Mutation::FileOperation).is_none());
        assert!(work.conflict_reason(Mutation::ComparisonSave).is_none());
        assert!(work.conflict_reason(Mutation::Properties).is_some());
        assert!(work.conflict_reason(Mutation::Storage).is_some());
        assert!(work.conflict_reason(Mutation::Network).is_some());
        assert!(work.conflict_reason(Mutation::Plugin).is_some());
        assert!(work.conflict_reason(Mutation::Components).is_some());
        assert!(work.conflict_reason(Mutation::CloudConfiguration).is_some());
    }

    #[test]
    fn existing_reason_priority_survives_multiple_overlapping_owners() {
        let mut work = WorkStatus {
            properties: true,
            network_connection: true,
            component_installation: true,
            ..Default::default()
        };
        assert_eq!(
            work.conflict_reason(Mutation::History),
            Some("Wait for the Properties change to finish before Undo or Redo.")
        );
        work.properties = false;
        assert_eq!(
            work.conflict_reason(Mutation::FileOperation),
            Some(
                "Wait for the network connection request to finish before starting another file operation."
            )
        );
        assert!(
            work.conflict_reason(Mutation::CloudConfiguration)
                .unwrap()
                .contains("file operations")
        );
        work.network_connection = false;
        assert_eq!(
            work.conflict_reason(Mutation::CloudConfiguration),
            Some("Wait for component installation before changing cloud configuration.")
        );
    }

    #[test]
    fn archive_handoff_keeps_its_narrow_policy_and_does_not_replace_owner_guards() {
        let mut work = WorkStatus {
            properties: true,
            saving: true,
            archive: true,
            ..Default::default()
        };
        assert!(work.conflict_reason(Mutation::ArchiveOpen).is_none());
        assert!(work.conflict_reason(Mutation::Storage).is_some());
        assert!(work.conflict_reason(Mutation::Network).is_some());
        work.plugin_action = true;
        assert!(work.conflict_reason(Mutation::ArchiveOpen).is_some());
    }
}
