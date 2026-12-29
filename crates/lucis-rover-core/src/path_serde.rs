//! Lossless persisted paths. Unicode paths keep their existing string representation; other
//! paths use an OS-tagged native encoding and cannot silently turn into display aliases.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Native {
    WindowsUtf16(Vec<u16>),
    UnixBytes(Vec<u8>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Text(String),
    Native(Native),
}

fn validate(path: &Path) -> Result<(), &'static str> {
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        Err("A filesystem path contains NUL.")
    } else {
        Ok(())
    }
}

pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    validate(path).map_err(ser::Error::custom)?;
    if let Some(text) = path.to_str() {
        return serializer.serialize_str(text);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        Native::WindowsUtf16(path.as_os_str().encode_wide().collect()).serialize(serializer)
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Native::UnixBytes(path.as_os_str().as_bytes().to_vec()).serialize(serializer)
    }
    #[cfg(not(any(windows, unix)))]
    {
        Err(ser::Error::custom(
            "Native path serialization is not supported on this OS.",
        ))
    }
}

impl Stored {
    fn into_path<E: de::Error>(self) -> Result<PathBuf, E> {
        let path = match self {
            Self::Text(text) => PathBuf::from(text),
            Self::Native(native) => decode_native(native)?,
        };
        validate(&path).map_err(E::custom)?;
        Ok(path)
    }
}

fn decode_native<E: de::Error>(native: Native) -> Result<PathBuf, E> {
    match native {
        Native::WindowsUtf16(units) => {
            #[cfg(windows)]
            {
                use std::{ffi::OsString, os::windows::ffi::OsStringExt};
                Ok(PathBuf::from(OsString::from_wide(&units)))
            }
            #[cfg(not(windows))]
            {
                let _ = units;
                Err(E::custom(
                    "A native Windows path cannot be read on this OS.",
                ))
            }
        }
        Native::UnixBytes(bytes) => {
            #[cfg(unix)]
            {
                use std::{ffi::OsString, os::unix::ffi::OsStringExt};
                Ok(PathBuf::from(OsString::from_vec(bytes)))
            }
            #[cfg(not(unix))]
            {
                let _ = bytes;
                Err(E::custom("A native Unix path cannot be read on this OS."))
            }
        }
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
    Stored::deserialize(deserializer)?.into_path()
}

struct Borrowed<'a>(&'a Path);

impl Serialize for Borrowed<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize(self.0, serializer)
    }
}

pub mod vec {
    use super::*;

    pub fn serialize<S: Serializer>(paths: &[PathBuf], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(paths.iter().map(|path| Borrowed(path)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<PathBuf>, D::Error> {
        Vec::<Stored>::deserialize(deserializer)?
            .into_iter()
            .map(Stored::into_path)
            .collect()
    }
}

pub mod option {
    use super::*;

    pub fn serialize<S: Serializer>(
        path: &Option<PathBuf>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match path {
            Some(path) => serializer.serialize_some(&Borrowed(path)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<PathBuf>, D::Error> {
        Option::<Stored>::deserialize(deserializer)?
            .map(Stored::into_path)
            .transpose()
    }
}

pub mod pairs {
    use super::*;

    pub fn serialize<S: Serializer, T: Serialize>(
        values: &[(PathBuf, T)],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(values.iter().map(|(path, value)| (Borrowed(path), value)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<Vec<(PathBuf, T)>, D::Error> {
        Vec::<(Stored, T)>::deserialize(deserializer)?
            .into_iter()
            .map(|(path, value)| path.into_path().map(|path| (path, value)))
            .collect()
    }
}
