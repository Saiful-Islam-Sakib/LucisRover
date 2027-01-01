//! Location providers: which backend serves an address and what it can do.
//!
//! Classification is lexical and lossless: it inspects the native path only and never converts
//! it for display. Mounted cloud drives (rclone/WinFsp), subst and mapped letters are ordinary
//! filesystem locations here. Archive members have typed locations, never synthetic OS paths.

use std::path::Path;

use crate::path::{is_ftp, is_network, is_recycle_bin, is_this_pc, server_of, wsl_location};

mod listing;
mod location;

pub use listing::{FilesystemProvider, ListSummary, LocationProvider, ProviderEntry, VirtualEntry};
pub use location::{ArchiveLocation, Location};

/// The backend responsible for an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// A local, mapped or mounted volume read through the filesystem.
    LocalFs,
    /// A path inside a WSL distribution (`\\wsl.localhost\<distro>` or `\\wsl$\<distro>`).
    Wsl,
    /// A UNC share or WebDAV path (`\\server\share\...`).
    RemoteShare,
    /// The app-drawn This PC page.
    ThisPc,
    /// The app-drawn Network page.
    NetworkPage,
    /// The app-drawn share list of a bare `\\server`.
    ServerPage,
    /// The app-drawn Recycle Bin page.
    RecycleBinPage,
    /// An `ftp://` address that only Explorer can open.
    Ftp,
    /// A typed, read-only location within an archive, not inferred from a filesystem path.
    Archive,
}

/// What a provider supports. Each flag is a capability, not a promise that a given item
/// allows the operation (permissions and media state still apply).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub list: bool,
    pub read: bool,
    pub mutate: bool,
    /// Listed, read and changed through the filesystem (listing, metadata, drop, file jobs).
    pub filesystem: bool,
    /// Drawn by the app itself rather than listed.
    pub app_page: bool,
    /// Only Windows Explorer can open it.
    pub explorer_only: bool,
    /// Names may be case-sensitive (Linux filesystems); a hint, not a per-folder fact.
    pub case_sensitive_hint: bool,
}

impl Provider {
    pub fn capabilities(self) -> Capabilities {
        let fs = |case_sensitive_hint| Capabilities {
            list: true,
            read: true,
            mutate: true,
            filesystem: true,
            app_page: false,
            explorer_only: false,
            case_sensitive_hint,
        };
        match self {
            Provider::LocalFs | Provider::RemoteShare => fs(false),
            Provider::Wsl => fs(true),
            Provider::ThisPc
            | Provider::NetworkPage
            | Provider::ServerPage
            | Provider::RecycleBinPage => Capabilities {
                list: false,
                read: false,
                mutate: false,
                filesystem: false,
                app_page: true,
                explorer_only: false,
                case_sensitive_hint: false,
            },
            Provider::Ftp => Capabilities {
                list: false,
                read: false,
                mutate: false,
                filesystem: false,
                app_page: false,
                explorer_only: true,
                case_sensitive_hint: false,
            },
            Provider::Archive => Capabilities {
                list: true,
                read: true,
                mutate: false,
                filesystem: false,
                app_page: false,
                explorer_only: false,
                case_sensitive_hint: true,
            },
        }
    }

    /// Why a filesystem operation cannot run here, or `None` when it can.
    pub fn unsupported_reason(self) -> Option<&'static str> {
        match self {
            Provider::ThisPc
            | Provider::NetworkPage
            | Provider::ServerPage
            | Provider::RecycleBinPage => {
                Some("This page is drawn by the app and is not a folder.")
            }
            Provider::Ftp => Some("FTP addresses can only be opened in Windows Explorer."),
            Provider::Archive => Some("Archive members use the read-only archive provider."),
            _ => None,
        }
    }
}

/// The provider for `path`.
pub fn classify(path: &Path) -> Provider {
    if is_this_pc(path) {
        Provider::ThisPc
    } else if is_network(path) {
        Provider::NetworkPage
    } else if is_recycle_bin(path) {
        Provider::RecycleBinPage
    } else if server_of(path).is_some() {
        Provider::ServerPage
    } else if is_ftp(path) {
        Provider::Ftp
    } else if wsl_location(path).is_some() {
        Provider::Wsl
    } else if is_unc(path) {
        Provider::RemoteShare
    } else {
        Provider::LocalFs
    }
}

/// Whether `path` is listed, read and changed through the filesystem.
pub fn is_filesystem(path: &Path) -> bool {
    classify(path).capabilities().filesystem
}

fn is_unc(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(
        path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::{is_page, network, server_path, this_pc};
    use std::path::PathBuf;

    #[test]
    fn classifies_every_location_kind() {
        let c = |s: &str| classify(Path::new(s));
        assert_eq!(classify(&this_pc()), Provider::ThisPc);
        assert_eq!(classify(&network()), Provider::NetworkPage);
        assert_eq!(classify(&server_path("nas")), Provider::ServerPage);
        assert_eq!(c("ftp://host/dir"), Provider::Ftp);
        assert_eq!(c(r"\\wsl.localhost\Ubuntu\home"), Provider::Wsl);
        assert_eq!(c(r"\\?\UNC\wsl$\Arch\etc"), Provider::Wsl);
        assert_eq!(c(r"\\nas\media\film"), Provider::RemoteShare);
        assert_eq!(c(r"\\?\UNC\nas\media"), Provider::RemoteShare);
        assert_eq!(c(r"\\host@SSL@444\DavWWWRoot\a"), Provider::RemoteShare);
        assert_eq!(c(r"C:\Users"), Provider::LocalFs);
        assert_eq!(c(r"\\?\C:\dot. "), Provider::LocalFs);
    }

    #[test]
    fn filesystem_capability_matches_page_and_ftp_policy() {
        for s in [
            r"C:\",
            r"\\nas",
            r"\\nas\share",
            r"\\wsl.localhost\Ubuntu",
            "ftp://h/x",
            crate::path::THIS_PC,
            crate::path::NETWORK,
            crate::path::RECYCLE_BIN,
        ] {
            let p = Path::new(s);
            assert_eq!(is_filesystem(p), !is_page(p) && !is_ftp(p), "{s}");
            assert_eq!(classify(p).unsupported_reason().is_none(), is_filesystem(p));
        }
        assert!(Provider::Wsl.capabilities().case_sensitive_hint);
        assert!(Provider::Ftp.capabilities().explorer_only);
        assert!(Provider::ThisPc.capabilities().app_page);
    }

    #[cfg(windows)]
    #[test]
    fn classification_keeps_native_names() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let mut units: Vec<u16> = r"\\nas\share\".encode_utf16().collect();
        units.push(0xD800);
        let path = PathBuf::from(OsString::from_wide(&units));
        assert_eq!(classify(&path), Provider::RemoteShare);
        let mut units: Vec<u16> = r"C:\".encode_utf16().collect();
        units.push(0xDC00);
        assert_eq!(
            classify(&PathBuf::from(OsString::from_wide(&units))),
            Provider::LocalFs
        );
    }
}
