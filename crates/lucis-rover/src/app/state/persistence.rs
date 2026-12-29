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
use std::time::Instant;

pub(crate) struct ConfigIssue {
    pub(crate) name: &'static str,
    pub(crate) error: String,
}

enum SaveMode {
    Scheduled,
    Explicit,
}

macro_rules! configuration_owners {
    ($($field:ident: $model:ty => $mode:ident),+ $(,)?) => {
        pub(crate) struct Persistence {
            $(pub(in crate::app) $field: Configuration<$model>),+,
            pub(in crate::app) last_save: Instant,
            pub(in crate::app) requested: bool,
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

            pub(in crate::app) fn retry(&mut self) {
                $(self.$field.retry();)+
                self.requested = true;
            }

            pub(in crate::app) fn issues(&self) -> Vec<ConfigIssue> {
                let mut issues = Vec::new();
                $(
                    if let Some(error) = self.$field.error() {
                        issues.push(ConfigIssue { name: self.$field.name(), error: error.to_owned() });
                    }
                )+
                issues
            }

            /// Undo history, unfinished transfers or Linux mounts couldn't be saved: closing now
            /// would lose them, so it waits. A failed scheduled file (settings, session and the
            /// like) only loses this window's latest changes to it, which were already reported.
            pub(in crate::app) fn explicit_failed(&self) -> bool {
                false $(|| (matches!(SaveMode::$mode, SaveMode::Explicit) && self.$field.error().is_some()))+
            }

            pub(in crate::app) fn abandon_failed(&mut self) {
                $(
                    if matches!(SaveMode::$mode, SaveMode::Scheduled) && self.$field.error().is_some() {
                        self.$field.abandon();
                    }
                )+
            }
        }
    };
}

configuration_owners! {
    settings: Settings => Scheduled,
    bookmarks: Bookmarks => Scheduled,
    tags: Tags => Scheduled,
    workspaces: Workspaces => Scheduled,
    search_folders: Vec<SearchFolder> => Scheduled,
    saved_searches: Vec<SavedSearch> => Scheduled,
    session: Session => Scheduled,
    journal: Journal => Explicit,
    queue: Vec<SavedTransfer> => Explicit,
    linux_mounts: Vec<LinuxMount> => Explicit,
}

#[cfg(test)]
mod tests;
