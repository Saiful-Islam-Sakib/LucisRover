pub(crate) use lucis_rover_core::tasks;

pub(crate) mod archive;
pub(crate) mod change_log;
pub(crate) mod checksum;
pub(crate) mod cloud;
pub(crate) mod column_facts;
pub(crate) mod column_listings;
pub(crate) mod content_candidates;
pub(crate) mod content_svc;
pub(crate) mod details;
pub(crate) mod documents;
pub(crate) mod external_launch;
pub(crate) mod file_edit;
pub(crate) mod folder_tips;
pub(crate) mod foldersize;
pub(crate) mod git;
pub(crate) mod highlight;
pub(crate) mod icon_loader;
pub(crate) mod index_svc;
pub(crate) mod instance;
pub(crate) mod listing_changes;
pub(crate) mod lock_holders;
pub(crate) mod operation_changes;
pub(crate) mod path_completion;
pub(crate) mod places;
pub(crate) mod plugins;
pub(crate) mod preview;
pub(crate) mod scan_receipts;
pub(crate) mod search;
pub(crate) mod search_scopes;
pub(crate) mod shell_host;
pub(crate) mod snippets;
pub(crate) mod stores;
pub(crate) mod terminal;
pub(crate) mod tools;
pub(crate) mod tree_children;
pub(crate) mod update;
pub(crate) mod wake;
pub(crate) mod watch;
pub(crate) mod wsl;
pub(crate) mod zipjob;

#[cfg(test)]
mod boundary_tests {
    use std::path::Path;

    /// Services stay renderer-independent so features can own lifetimes and views stay thin.
    /// Only the watcher adapter schedules egui repaints. Test files may build feature types.
    #[test]
    fn services_do_not_depend_on_the_renderer_or_views() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/services");
        let forbidden = [
            "egui::",
            "eframe",
            "epaint",
            "winit",
            "crate::ui",
            "crate::views",
            "crate::features",
            "crate::app",
        ];
        let mut offenders = Vec::new();
        let mut pending = vec![root.clone()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let relative = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let is_test = relative.ends_with("tests.rs") || relative.contains("/tests/");
                // mod.rs holds this list; watch.rs is the documented repaint adapter.
                if matches!(relative.as_str(), "watch.rs" | "mod.rs")
                    || is_test
                    || path.extension().is_none_or(|e| e != "rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for token in forbidden {
                    if text.contains(token) {
                        offenders.push(format!("{relative}: {token}"));
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "renderer/view dependencies in services: {offenders:?}"
        );
    }
}
