//! Reads this user's Recycle Bin on every fixed drive from its `$I` records, the same records
//! `record.rs` writes and `shell.rs` verifies. Listing only reads; restore and permanent deletion
//! run as operation steps (`Step::Restore`, `Step::Delete`) so they are journaled and reported.

#![forbid(unsafe_code)]

use super::{Ticket, record::read_record, shell::data_path};
use crate::fs::{osfs, volume::fixed_drives};
use lucis_rover_core::tasks::CancelToken;
use std::{
    io,
    path::{Path, PathBuf},
};

/// One deleted item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinItem {
    /// Where the item lived before it was deleted.
    pub original: PathBuf,
    /// When it was deleted, as a FILETIME (100 ns ticks since 1601-01-01 UTC).
    pub deleted: i64,
    /// The size Windows recorded at deletion (a folder's is its contents').
    pub size: u64,
    pub is_dir: bool,
    /// The `$I…` record.
    pub info: PathBuf,
    /// The `$R…` data: the file or folder itself.
    pub data: PathBuf,
}

impl BinItem {
    /// What `Step::Restore` needs to put exactly this item back.
    pub fn ticket(&self) -> Ticket {
        Ticket {
            original: self.original.clone(),
            handle: self.info.clone(),
        }
    }
}

/// Every item found, plus the folders or records that couldn't be read.
#[derive(Debug, Default)]
pub struct Listing {
    pub items: Vec<BinItem>,
    pub errors: Vec<String>,
}

/// The current user's Recycle Bin on every fixed drive. A drive without one is skipped.
pub fn list_all(cancel: &CancelToken) -> io::Result<Listing> {
    let sid = crate::identity::current_user_sid()?;
    let mut listing = Listing::default();
    for letter in fixed_drives() {
        if cancel.is_cancelled() {
            break;
        }
        let bin = PathBuf::from(format!("{letter}:\\"))
            .join("$Recycle.Bin")
            .join(&sid);
        if !osfs::exists(&bin) {
            continue;
        }
        match list_bin(&bin, &mut listing) {
            Ok(()) => {}
            Err(error) => listing.errors.push(format!("{}: {error}", bin.display())),
        }
    }
    Ok(listing)
}

/// Adds the items of one `$Recycle.Bin\<SID>` folder. A record whose data is gone is stale
/// (Explorer hides those too) and is left out; an unreadable record is reported.
pub fn list_bin(bin: &Path, listing: &mut Listing) -> io::Result<()> {
    for entry in osfs::read_dir(bin)? {
        let entry = entry?;
        let name = entry.file_name();
        if !name.as_encoded_bytes().starts_with(b"$I") {
            continue;
        }
        let info = entry.path();
        let data = data_path(&info)?;
        let Ok(meta) = osfs::symlink_metadata(&data) else {
            continue;
        };
        match read_record(&info) {
            Ok(record) => listing.items.push(BinItem {
                original: record.original,
                deleted: record.deleted,
                size: record.size,
                is_dir: meta.is_dir(),
                info,
                data,
            }),
            Err(error) => listing.errors.push(format!("{}: {error}", info.display())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::recycle::record::info_file_bytes;
    use std::time::{Duration, SystemTime};

    #[test]
    fn lists_records_with_their_data_and_skips_stale_or_foreign_entries() {
        // An owned folder shaped like a bin; the real Recycle Bin is never touched.
        let bin = std::env::temp_dir().join(format!("lucis-bin-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bin);
        std::fs::create_dir_all(&bin).unwrap();
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let file = Path::new(r"C:\Users\someone\report.txt");
        std::fs::write(bin.join("$IAB12.txt"), info_file_bytes(file, 42, when)).unwrap();
        std::fs::write(bin.join("$RAB12.txt"), b"data").unwrap();
        let folder = Path::new(r"D:\Projects\old");
        std::fs::write(bin.join("$ICD34"), info_file_bytes(folder, 4096, when)).unwrap();
        std::fs::create_dir(bin.join("$RCD34")).unwrap();
        // Stale record: its data is gone.
        std::fs::write(bin.join("$IEF56"), info_file_bytes(file, 1, when)).unwrap();
        // Unreadable record with data present.
        std::fs::write(bin.join("$IGH78"), b"junk").unwrap();
        std::fs::write(bin.join("$RGH78"), b"x").unwrap();
        std::fs::write(bin.join("desktop.ini"), b"").unwrap();

        let mut listing = Listing::default();
        list_bin(&bin, &mut listing).unwrap();
        listing.items.sort_by(|a, b| a.original.cmp(&b.original));
        assert_eq!(listing.items.len(), 2);
        let report = &listing.items[0];
        assert_eq!(report.original, file);
        assert_eq!(report.size, 42);
        assert!(!report.is_dir);
        assert_eq!(report.data, bin.join("$RAB12.txt"));
        assert_eq!(report.ticket().handle, bin.join("$IAB12.txt"));
        let old = &listing.items[1];
        assert_eq!(old.original, folder);
        assert!(old.is_dir && old.size == 4096);
        assert_eq!(old.deleted, listing.items[0].deleted);
        assert_eq!(listing.errors.len(), 1);
        assert!(listing.errors[0].contains("$IGH78"));
        std::fs::remove_dir_all(&bin).unwrap();
    }
}
