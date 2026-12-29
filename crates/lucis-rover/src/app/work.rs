//! Cached owner status shared by close coordination and cross-feature admission.

use super::App;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Accepted,
    Reader,
    QuietReader,
    Persistence,
    Observation,
    /// Shown in Activity only: changes no close or admission decision and never ends up in
    /// Activity's ended list (work the app starts on its own).
    Background,
}

struct Owner {
    kind: Kind,
    /// Shown in Activity and the close prompt; empty for internal state.
    label: &'static str,
    running: fn(&WorkStatus) -> bool,
}

macro_rules! work_registry {
    ($($field:ident: $kind:ident, $label:literal => $read:expr),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Default)]
        pub(crate) struct WorkStatus {
            $(pub(crate) $field: bool),+
        }

        const OWNERS: &[Owner] = &[
            $(Owner {
                kind: Kind::$kind,
                label: $label,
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
    saving: Accepted, "Saving compared files" => |app: &App| app.file_diff_saving(),
    archive: Accepted, "Opening files from an archive" => |app: &App| app.features.archive.opening(),
    properties: Accepted, "Applying Properties changes" => |app: &App| app.features.props.is_editing(),
    launches: Accepted, "Opening applications" => |app: &App| app.services.external_launches.is_busy(),
    shell: Accepted, "Windows shell requests" => |app: &App| app.services.shell.is_busy(),
    administrator_health: Accepted, "Administrator drive-health read" => |app: &App| app.features.drive_health.administrator_running(),
    storage: Accepted, "Storage request" => |app: &App| app.features.storage.actions_running(),
    network_connection: Accepted, "Network connection request" => |app: &App| app.features.network.connections_running(),
    plugin_action: Accepted, "Plugin action" => |app: &App| app.features.plugins.actions_running(),
    component_installation: Accepted, "Installing components" => |app: &App| app.services.components.installing(),
    cloud_configuration: Accepted, "Cloud connection setup" => |app: &App| app.features.cloud.configuration_running(),
    app_update: Accepted, "App update" => |app: &App| app.services.updater.user_busy(),
    app_upkeep: Accepted, "" => |app: &App| app.services.updater.is_busy() && !app.services.updater.user_busy(),
    terminal: Accepted, "" => |app: &App| app.terminal_busy(),
    inventory: Reader, "Reading drives and WSL" => |app: &App| app.features.storage.inventory_running(),
    health: Reader, "Reading drive health" => |app: &App| app.features.drive_health.native_running(),
    network_reads: Reader, "Finding network computers and shares" => |app: &App| app.features.network.reads_running(),
    plugin_columns: Reader, "Plugin columns" => |app: &App| app.features.plugins.columns.is_busy(),
    plugin_discovery: Reader, "Loading plugins" => |app: &App| app.features.plugins.discovery_running(),
    component_reads: Reader, "Checking components" => |app: &App| app.services.components.reads_running(),
    cloud_reads: Reader, "Checking cloud tools" => |app: &App| app.features.cloud.tools_running(),
    archive_catalogs: QuietReader, "Reading archive contents" => |app: &App| app.features.archive.loading() || app.navigation.sides.iter().any(|side| side.tabs.iter().any(|tab| tab.archive.as_ref().is_some_and(|archive| archive.loading()))),
    index: QuietReader, "" => |app: &App| app.services.index.is_busy(),
    content: QuietReader, "" => |app: &App| app.services.content.is_busy(),
    shell_host: QuietReader, "" => |app: &App| app.services.shell.is_running(),
    configuration_writes: QuietReader, "" => |app: &App| app.persistence.busy(),
    configuration_persistence: Persistence, "" => |app: &App| app.persistence.pending(),
    operation_persistence: Persistence, "" => |app: &App| app.features.ops.persistence_pending(),
    storage_persistence: Persistence, "" => |app: &App| app.features.storage.persistence_pending(),
    cloud_persistence: Persistence, "" => |app: &App| app.features.cloud.persistence_pending(),
    operations: Observation, "" => |app: &App| app.features.ops.busy(),
    transfers: Observation, "" => |app: &App| app.features.ops.jobs_running(),
    programs: Observation, "Windows program request" => |app: &App| app.features.ops.programs.is_busy(),
    cloud_mounts: Observation, "" => |app: &App| app.features.cloud.mounts_block_close(app.preferences.settings.cloud_keep_connected),
    unsaved: Observation, "" => |app: &App| app.file_diff_dirty(),
    storage_changes: Observation, "" => |app: &App| app.features.storage.changing_storage(),
    configuration_error: Observation, "" => |app: &App| app.persistence.failed(),
    checksums: Observation, "Calculating checksums" => |app: &App| app.features.checksums.as_ref().is_some_and(|c| c.running()),
    disk_usage: Observation, "Scanning disk usage" => |app: &App| app.features.disk_usage.as_ref().is_some_and(|d| d.scanning()),
    duplicates: Observation, "Finding duplicate files" => |app: &App| app.features.dups.as_ref().is_some_and(|d| d.scanning()),
    compare: Observation, "Comparing the two panes" => |app: &App| app.features.compare.as_ref().is_some_and(|c| c.scanning()),
    indexing: Background, "Indexing names for search" => |app: &App| app.services.index.shared().is_some_and(|s| matches!(s.phase(), crate::index_svc::Phase::Loading | crate::index_svc::Phase::Scanning)),
    content_indexing: Background, "Indexing file contents" => |app: &App| app.services.content.shared().is_some_and(|s| s.phase() == crate::content_svc::Phase::Indexing),
}

impl WorkStatus {
    fn any(&self, kind: Kind) -> bool {
        OWNERS
            .iter()
            .any(|owner| owner.kind == kind && (owner.running)(self))
    }

    /// What is running, in words, for Activity and the close prompt.
    pub(crate) fn labels(&self) -> Vec<&'static str> {
        OWNERS
            .iter()
            .filter(|owner| !owner.label.is_empty() && (owner.running)(self))
            .map(|owner| owner.label)
            .collect()
    }

    /// What Activity lists: running work without the search indexes, which keep themselves up to date.
    pub(crate) fn activity_labels(&self) -> Vec<&'static str> {
        OWNERS
            .iter()
            .filter(|owner| {
                !owner.label.is_empty() && owner.kind != Kind::Background && (owner.running)(self)
            })
            .map(|owner| owner.label)
            .collect()
    }

    /// The running work the user started (not background reads), for Activity's ended list.
    pub(crate) fn user_labels(&self) -> Vec<&'static str> {
        OWNERS
            .iter()
            .filter(|owner| {
                !owner.label.is_empty()
                    && matches!(owner.kind, Kind::Accepted | Kind::Observation)
                    && (owner.running)(self)
            })
            .map(|owner| owner.label)
            .collect()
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
        assert_eq!(work.labels(), ["Reading drives and WSL"]);
        assert!(
            work.user_labels().is_empty(),
            "background reads never end up as user work"
        );
        let indexing = WorkStatus {
            indexing: true,
            checksums: true,
            ..Default::default()
        };
        assert_eq!(
            indexing.labels(),
            ["Calculating checksums", "Indexing names for search"]
        );
        assert_eq!(indexing.user_labels(), ["Calculating checksums"]);
        assert_eq!(indexing.activity_labels(), ["Calculating checksums"]);
        assert!(!indexing.readers_running() && !indexing.close_work());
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
