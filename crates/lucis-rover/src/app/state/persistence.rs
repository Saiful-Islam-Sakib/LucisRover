//! Typed configuration owners and serialized publication scheduling for the window.

use crate::{
    bookmarks::Bookmarks,
    features::{
        jobs::state::SavedTransfer, search::state::SavedSearch,
        search_folders::state::SearchFolder, storage::state::LinuxMount,
    },
    services::stores::config::Configuration,
    session::Session,
    settings::Settings,
    tags::Tags,
    workspaces::Workspaces,
};
use lucis_rover_core::tasks::Wake;
use lucis_rover_ops::journal::Journal;
use std::{path::PathBuf, time::Instant};

pub(crate) struct ConfigIssue {
    pub(crate) id: ConfigId,
    pub(crate) name: &'static str,
    pub(crate) path: Option<PathBuf>,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
    pub(crate) reviewing: bool,
    pub(crate) preserved: Vec<PathBuf>,
}

enum SaveMode {
    Scheduled,
    Explicit,
}

macro_rules! configuration_owners {
    ($($field:ident: $model:ty => $id:ident($mode:ident)),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(crate) enum ConfigId {
            $($id),+
        }

        pub(crate) struct Persistence {
            $(pub(in crate::app) $field: Configuration<$model>),+,
            pub(in crate::app) last_save: Instant,
            pub(in crate::app) requested: bool,
            /// The problems the recovery dialog was closed on; it reopens when they change.
            pub(in crate::app) hidden: Vec<String>,
        }

        impl Persistence {
            pub(crate) fn busy(&self) -> bool {
                $(self.$field.busy())||+
            }

            pub(crate) fn pending(&self) -> bool {
                $(self.$field.pending())||+
            }

            pub(crate) fn failed(&self) -> bool {
                $(self.$field.error().is_some())||+
            }

            pub(in crate::app) fn poll(&mut self, wake: &Wake) -> Vec<String> {
                $(self.$field.poll();)+
                self.drive(wake);
                [$(self.$field.take_notice()),+].into_iter().flatten().collect()
            }

            pub(in crate::app) fn drive(&mut self, wake: &Wake) {
                if !self.requested || self.busy() {
                    return;
                }
                $(
                    if matches!(SaveMode::$mode, SaveMode::Scheduled) {
                        self.$field.save(wake);
                        if self.$field.busy() {
                            return;
                        }
                    }
                )+
                self.requested = false;
            }

            pub(in crate::app) fn retry(&mut self, id: Option<ConfigId>) {
                match id {
                    $(Some(ConfigId::$id) => self.$field.retry()),+,
                    None => { $(self.$field.retry();)+ }
                }
                self.requested = true;
            }

            pub(in crate::app) fn issues(&self) -> Vec<ConfigIssue> {
                let mut issues = Vec::new();
                $(
                    if self.$field.error().is_some() || self.$field.reviewing()
                        || !self.$field.preserved().is_empty()
                    {
                        issues.push(ConfigIssue {
                            id: ConfigId::$id,
                            name: self.$field.name(),
                            path: self.$field.path().map(PathBuf::from),
                            error: self.$field.error().map(str::to_owned),
                            busy: self.busy(),
                            reviewing: self.$field.reviewing(),
                            preserved: self.$field.preserved().to_vec(),
                        });
                    }
                )+
                issues
            }

            /// Only files the window saves on its own schedule failed (settings, session,
            /// bookmarks and the like): closing without them loses nothing but this window's
            /// unsaved changes. Undo history, transfers and Linux mounts never qualify.
            pub(in crate::app) fn can_close_without_saving(&self) -> bool {
                self.failed()
                    $(&& (matches!(SaveMode::$mode, SaveMode::Scheduled) || self.$field.error().is_none()))+
            }

            pub(in crate::app) fn abandon_failed(&mut self) {
                $(
                    if matches!(SaveMode::$mode, SaveMode::Scheduled) && self.$field.error().is_some() {
                        self.$field.abandon();
                    }
                )+
            }

            pub(in crate::app) fn dismiss(&mut self, id: ConfigId) {
                match id {
                    $(ConfigId::$id => self.$field.dismiss_archives()),+
                }
            }

            pub(in crate::app) fn cancel_review(&mut self, id: ConfigId) {
                match id {
                    $(ConfigId::$id => self.$field.cancel_review()),+
                }
            }

            pub(in crate::app) fn folder(&self, id: ConfigId) -> Option<PathBuf> {
                match id {
                    $(ConfigId::$id => self.$field.path()),+
                }.and_then(|path| path.parent()).map(PathBuf::from)
            }
        }
    };
}

configuration_owners! {
    settings: Settings => Settings(Scheduled),
    bookmarks: Bookmarks => Bookmarks(Scheduled),
    tags: Tags => Tags(Scheduled),
    workspaces: Workspaces => Workspaces(Scheduled),
    search_folders: Vec<SearchFolder> => SearchFolders(Scheduled),
    saved_searches: Vec<SavedSearch> => SavedSearches(Scheduled),
    session: Session => Session(Scheduled),
    journal: Journal => Journal(Explicit),
    queue: Vec<SavedTransfer> => Queue(Explicit),
    linux_mounts: Vec<LinuxMount> => LinuxMounts(Explicit),
}

#[cfg(test)]
mod tests;
