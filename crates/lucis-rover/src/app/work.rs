//! Cached owner status shared by close coordination and cross-feature admission.

use super::App;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Accepted,
    Reader,
    QuietReader,
    Persistence,
    Observation,
}

struct Owner {
    kind: Kind,
    running: fn(&WorkStatus) -> bool,
}

macro_rules! work_registry {
    ($($field:ident: $kind:ident => $read:expr),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Default)]
        pub(crate) struct WorkStatus {
            $(pub(crate) $field: bool),+
        }

        const OWNERS: &[Owner] = &[
            $(Owner {
                kind: Kind::$kind,
                running: |status| status.$field,
            }),+
        ];

        impl App {
            pub(crate) fn work_status(&self) -> WorkStatus {
                WorkStatus {
                    $($field: ($read)(self)),+
                }
            }
        }
    };
}

work_registry! {
    saving: Accepted => |app: &App| app.file_diff_saving(),
    archive: Accepted => |app: &App| app.features.archive.opening(),
    properties: Accepted => |app: &App| app.features.props.is_editing(),
    launches: Accepted => |app: &App| app.services.external_launches.is_busy(),
    shell: Accepted => |app: &App| app.services.shell.is_busy(),
    administrator_health: Accepted => |app: &App| app.features.drive_health.administrator_running(),
    storage: Accepted => |app: &App| app.features.storage.actions_running(),
    network_connection: Accepted => |app: &App| app.features.network.connections_running(),
    plugin_action: Accepted => |app: &App| app.features.plugins.actions_running(),
    component_installation: Accepted => |app: &App| app.services.components.installing(),
    cloud_configuration: Accepted => |app: &App| app.features.cloud.configuration_running(),
    app_update: Accepted => |app: &App| app.services.updater.is_busy(),
    terminal: Accepted => |app: &App| app.terminal_busy(),
    inventory: Reader => |app: &App| app.features.storage.inventory_running(),
    health: Reader => |app: &App| app.features.drive_health.native_running(),
    network_reads: Reader => |app: &App| app.features.network.reads_running(),
    plugin_columns: Reader => |app: &App| app.features.plugins.columns.is_busy(),
    plugin_discovery: Reader => |app: &App| app.features.plugins.discovery_running(),
    component_reads: Reader => |app: &App| app.services.components.reads_running(),
    cloud_reads: Reader => |app: &App| app.features.cloud.tools_running(),
    archive_catalogs: QuietReader => |app: &App| app.features.archive.loading() || app.navigation.sides.iter().any(|side| side.tabs.iter().any(|tab| tab.archive.as_ref().is_some_and(|archive| archive.loading()))),
    index: QuietReader => |app: &App| app.services.index.is_busy(),
    content: QuietReader => |app: &App| app.services.content.is_busy(),
    shell_host: QuietReader => |app: &App| app.services.shell.is_running(),
    configuration_writes: QuietReader => |app: &App| app.persistence.busy(),
    configuration_persistence: Persistence => |app: &App| app.persistence.pending(),
    operation_persistence: Persistence => |app: &App| app.features.ops.persistence_pending(),
    storage_persistence: Persistence => |app: &App| app.features.storage.persistence_pending(),
    cloud_persistence: Persistence => |app: &App| app.features.cloud.persistence_pending(),
    operations: Observation => |app: &App| app.features.ops.busy(),
    transfers: Observation => |app: &App| app.features.ops.jobs_running(),
    programs: Observation => |app: &App| app.features.ops.programs.is_busy(),
    cloud_mounts: Observation => |app: &App| app.features.cloud.mounts_running(),
    unsaved: Observation => |app: &App| app.file_diff_dirty(),
    storage_changes: Observation => |app: &App| app.features.storage.changing_storage(),
    configuration_error: Observation => |app: &App| app.persistence.failed(),
}

impl WorkStatus {
    fn any(&self, kind: Kind) -> bool {
        OWNERS
            .iter()
            .any(|owner| owner.kind == kind && (owner.running)(self))
    }

    pub(crate) fn accepted_running(&self) -> bool {
        self.any(Kind::Accepted)
    }

    pub(crate) fn readers_running(&self) -> bool {
        self.any(Kind::Reader) || self.any(Kind::QuietReader)
    }

    pub(crate) fn visible_readers(&self) -> bool {
        self.any(Kind::Reader)
    }

    pub(crate) fn persistence_pending(&self) -> bool {
        self.any(Kind::Persistence)
    }

    pub(crate) fn close_work(&self) -> bool {
        self.accepted_running()
            || self.cloud_mounts
            || self.storage_persistence
            || self.cloud_persistence
            || self.configuration_error
    }

    pub(crate) fn can_stop_mounts(&self) -> bool {
        !self.operations && !self.accepted_running() && !self.persistence_pending()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::Ops;

    #[test]
    fn accepted_work_requires_confirmation_but_read_only_work_can_begin_cancellation() {
        let mut ops = Ops::default();
        let mut work = WorkStatus {
            properties: true,
            inventory: true,
            ..Default::default()
        };
        assert!(ops.gate_close(work.close_work(), work.unsaved));
        assert!(ops.confirm_quit);
        ops.cancel_closing();
        work.properties = false;
        assert!(!ops.gate_close(work.close_work(), work.unsaved));
        assert!(!ops.confirm_quit);
        assert!(work.readers_running() && work.visible_readers());
    }

    #[test]
    fn mount_stop_waits_for_accepted_effects_and_all_unpublished_operation_state() {
        let mut ops = Ops::default();
        ops.quitting = true;
        let mut work = WorkStatus {
            operations: true,
            saving: true,
            storage_persistence: true,
            cloud_mounts: true,
            network_reads: true,
            ..Default::default()
        };
        assert!(!work.can_stop_mounts());
        work.operations = false;
        work.saving = false;
        assert!(!work.can_stop_mounts());
        work.storage_persistence = false;
        work.operation_persistence = true;
        assert!(!work.can_stop_mounts());
        work.operation_persistence = false;
        assert!(work.can_stop_mounts());
        assert!(!ops.quit_ready(work.accepted_running() || work.cloud_mounts));
        work.cloud_mounts = false;
        assert!(ops.quit_ready(work.accepted_running() || work.cloud_mounts));
        assert!(work.readers_running(), "Native discovery must still finish");
        work.network_reads = false;
        assert!(!work.readers_running());
    }

    #[test]
    fn idle_native_hosts_and_indexes_wait_without_becoming_accepted_dialog_work() {
        let mut ops = Ops::default();
        let mut work = WorkStatus {
            shell_host: true,
            index: true,
            content: true,
            ..Default::default()
        };
        assert!(work.readers_running());
        assert!(!work.visible_readers());
        assert!(!ops.gate_close(work.close_work(), work.unsaved));
        work.component_reads = true;
        assert!(work.visible_readers());
        assert!(!work.accepted_running());
    }

    #[test]
    fn ordinary_configuration_waits_quietly_but_failed_configuration_requires_confirmation() {
        let mut work = WorkStatus {
            configuration_writes: true,
            configuration_persistence: true,
            ..Default::default()
        };
        assert!(work.readers_running() && !work.visible_readers());
        assert!(work.persistence_pending() && !work.can_stop_mounts());
        assert!(!work.close_work());
        work.configuration_writes = false;
        work.configuration_error = true;
        assert!(work.close_work() && work.persistence_pending());
        assert!(!work.readers_running());
    }
}
