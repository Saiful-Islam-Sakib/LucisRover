use super::FileReference;
#[cfg(not(windows))]
use super::{CreationError, FileIdentity, copy::CopyResult};
use lucis_rover_core::links::LinkKind;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, SeqAccess, Visitor},
};
#[cfg(not(windows))]
use std::path::Path;
use std::{fmt, io};

pub(super) const JUNCTION: u32 = 0xa000_0003;
pub(super) const SYMBOLIC: u32 = 0xa000_000c;
pub(super) const MAX_REPARSE_BYTES: usize = 16 * 1024;

/// Bounded, validated Windows reparse data, including native UTF-16 and relative-link flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SnapshotData")]
pub struct LinkSnapshot {
    directory: bool,
    data: Vec<u8>,
}

#[derive(Deserialize)]
struct SnapshotData {
    directory: bool,
    #[serde(deserialize_with = "bounded_data")]
    data: Vec<u8>,
}

impl TryFrom<SnapshotData> for LinkSnapshot {
    type Error = io::Error;

    fn try_from(value: SnapshotData) -> io::Result<Self> {
        Self::new(value.directory, value.data)
    }
}

impl LinkSnapshot {
    pub(super) fn new(directory: bool, data: Vec<u8>) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "the native link data is incomplete or invalid",
            )
        };
        if data.len() < 16 || data.len() > MAX_REPARSE_BYTES {
            return Err(invalid());
        }
        let word = |at| u16::from_le_bytes([data[at], data[at + 1]]) as usize;
        if word(4) + 8 != data.len() {
            return Err(invalid());
        }
        let tag = u32::from_le_bytes(data[..4].try_into().map_err(|_| invalid())?);
        let base = match tag {
            JUNCTION if directory => 16,
            SYMBOLIC if data.len() >= 20 => {
                let flags = u32::from_le_bytes(data[16..20].try_into().map_err(|_| invalid())?);
                if flags & !1 != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "these symbolic-link flags aren't supported",
                    ));
                }
                20
            }
            JUNCTION | SYMBOLIC => return Err(invalid()),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "this reparse-point kind isn't supported",
                ));
            }
        };
        for (offset, length, required) in [(word(8), word(10), true), (word(12), word(14), false)] {
            if !offset.is_multiple_of(2) || !length.is_multiple_of(2) || (required && length == 0) {
                return Err(invalid());
            }
            let name = data
                .get(base + offset..base + offset + length)
                .ok_or_else(invalid)?;
            if name.as_chunks::<2>().0.contains(&[0, 0]) {
                return Err(invalid());
            }
        }
        Ok(Self { directory, data })
    }

    pub fn kind(&self) -> LinkKind {
        if self.data[..4] == JUNCTION.to_le_bytes() {
            LinkKind::Junction
        } else {
            LinkKind::Symbolic
        }
    }

    #[cfg(windows)]
    pub(super) fn directory(&self) -> bool {
        self.directory
    }

    #[cfg(windows)]
    pub(super) fn data(&self) -> &[u8] {
        &self.data
    }

    /// The target text to give CreateSymbolicLinkW so it rebuilds this symbolic link.
    /// Prefers the print name; otherwise converts the NT substitute name.
    #[cfg(windows)]
    pub(super) fn symbolic_target(&self) -> io::Result<std::ffi::OsString> {
        use std::os::windows::ffi::OsStringExt;
        if self.kind() != LinkKind::Symbolic {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the link data isn't a symbolic link",
            ));
        }
        let word = |at: usize| u16::from_le_bytes([self.data[at], self.data[at + 1]]) as usize;
        let units = |offset: usize, length: usize| -> Vec<u16> {
            self.data[20 + offset..20 + offset + length]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect()
        };
        let print = units(word(12), word(14));
        if !print.is_empty() {
            return Ok(std::ffi::OsString::from_wide(&print));
        }
        let substitute = units(word(8), word(10));
        let nt: Vec<u16> = r"\??\".encode_utf16().collect();
        let unc: Vec<u16> = r"\??\UNC\".encode_utf16().collect();
        let target = if substitute.starts_with(&unc) {
            r"\\"
                .encode_utf16()
                .chain(substitute[unc.len()..].iter().copied())
                .collect()
        } else if let Some(rest) = substitute.strip_prefix(nt.as_slice()) {
            rest.to_vec()
        } else {
            substitute
        };
        Ok(std::ffi::OsString::from_wide(&target))
    }
}

fn bounded_data<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    struct Bytes;
    impl<'de> Visitor<'de> for Bytes {
        type Value = Vec<u8>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("at most 16 KiB of native reparse data")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut values: A) -> Result<Vec<u8>, A::Error> {
            let mut data =
                Vec::with_capacity(values.size_hint().unwrap_or(0).min(MAX_REPARSE_BYTES));
            while let Some(value) = values.next_element::<u8>()? {
                if data.len() == MAX_REPARSE_BYTES {
                    return Err(de::Error::custom("the native reparse data exceeds 16 KiB"));
                }
                data.push(value);
            }
            Ok(data)
        }
    }
    deserializer.deserialize_seq(Bytes)
}

#[cfg(windows)]
pub use super::links_windows::{
    copy_junction, copy_link, create_hard_link, create_junction, create_symbolic_link, link_kind,
    read_link, remove_link, restore_link,
};

#[cfg(not(windows))]
pub fn create_symbolic_link(_: &Path, _: &Path, _: bool) -> Result<FileIdentity, CreationError> {
    Err(CreationError {
        error: unsupported(),
        uncertain: false,
    })
}

#[cfg(not(windows))]
pub fn copy_link(_: &Path, _: &Path) -> CopyResult {
    Err(super::copy::CopyError::before_copy(unsupported()))
}

#[cfg(not(windows))]
pub fn create_hard_link(_: &Path, _: &Path) -> Result<FileIdentity, CreationError> {
    Err(CreationError {
        error: unsupported(),
        uncertain: false,
    })
}

#[cfg(not(windows))]
pub fn create_junction(_: &Path, _: &Path) -> Result<FileIdentity, CreationError> {
    Err(CreationError {
        error: unsupported(),
        uncertain: false,
    })
}

#[cfg(not(windows))]
pub fn copy_junction(_: &Path, _: &Path) -> CopyResult {
    Err(super::copy::CopyError::before_copy(unsupported()))
}

#[cfg(not(windows))]
pub fn read_link(_: &Path) -> io::Result<LinkSnapshot> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn link_kind(_: &Path) -> io::Result<LinkKind> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn remove_link(_: &Path, _: FileIdentity) -> io::Result<LinkSnapshot> {
    Err(unsupported())
}

#[cfg(not(windows))]
pub fn restore_link(_: &Path, _: &LinkSnapshot) -> Result<FileIdentity, CreationError> {
    Err(CreationError {
        error: unsupported(),
        uncertain: false,
    })
}

impl FileReference {
    /// Compares actual no-follow reparse objects while callers retain their read leases.
    pub fn same_link_as(&self, other: &Self) -> io::Result<bool> {
        #[cfg(windows)]
        {
            super::links_windows::same_link(self, other)
        }
        #[cfg(not(windows))]
        {
            let _ = other;
            Err(unsupported())
        }
    }
}

#[cfg(not(windows))]
fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "owned link operations aren't supported by this adapter",
    )
}
