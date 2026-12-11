use std::{
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Deserializer, Serialize};

use super::{Capabilities, Provider, classify};

/// Archive namespace identity. The container stays native; members are slash-separated,
/// case-sensitive archive names, not paths that can be passed to filesystem mutations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveLocation {
    #[serde(with = "crate::path_serde")]
    container: PathBuf,
    #[serde(deserialize_with = "deserialize_member")]
    member: String,
}

fn validate_member(member: &str) -> io::Result<()> {
    if !member.is_empty()
        && member.split('/').any(|part| {
            part.is_empty()
                || matches!(part, "." | "..")
                || part.contains('\\')
                || part.contains(':')
                || part.chars().any(char::is_control)
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid archive member location.",
        ));
    }
    Ok(())
}

fn deserialize_member<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let member = String::deserialize(deserializer)?;
    validate_member(&member).map_err(serde::de::Error::custom)?;
    Ok(member)
}

impl ArchiveLocation {
    pub fn root(container: PathBuf) -> Self {
        Self {
            container,
            member: String::new(),
        }
    }

    pub fn new(container: PathBuf, member: String) -> io::Result<Self> {
        validate_member(&member)?;
        Ok(Self { container, member })
    }

    pub fn container(&self) -> &Path {
        &self.container
    }

    pub fn member(&self) -> &str {
        &self.member
    }

    pub fn child(&self, name: &str) -> io::Result<Self> {
        if name.is_empty() || name.contains('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected one archive child name.",
            ));
        }
        let member = if self.member.is_empty() {
            name.into()
        } else {
            format!("{}/{name}", self.member)
        };
        Self::new(self.container.clone(), member)
    }

    pub fn parent(&self) -> Option<Self> {
        if self.member.is_empty() {
            return None;
        }
        let member = self
            .member
            .rsplit_once('/')
            .map_or("", |(parent, _)| parent);
        Some(Self {
            container: self.container.clone(),
            member: member.into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    Filesystem(PathBuf),
    Archive(ArchiveLocation),
}

impl Location {
    pub fn filesystem_path(&self) -> Option<&Path> {
        match self {
            Self::Filesystem(path) => Some(path),
            Self::Archive(_) => None,
        }
    }

    pub fn capabilities(&self) -> Capabilities {
        match self {
            Self::Filesystem(path) => classify(path),
            Self::Archive(_) => Provider::Archive,
        }
        .capabilities()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_names_cannot_escape_or_become_filesystem_targets() {
        let root = ArchiveLocation::root(PathBuf::from(r"C:\native. \sample.zip"));
        let child = root.child("docs").unwrap().child("ReadMe").unwrap();
        assert_eq!(child.member(), "docs/ReadMe");
        assert_eq!(child.parent().unwrap().parent().unwrap(), root);
        assert!(root.parent().is_none());
        assert_ne!(root.child("ReadMe").unwrap(), root.child("readme").unwrap());
        for bad in ["", ".", "..", "a/b", r"a\b", "\0"] {
            assert!(root.child(bad).is_err(), "{bad:?}");
        }
        for bad in [
            "/absolute",
            "C:/absolute",
            "C:relative",
            "../parent",
            "a/../b",
            "a//b",
            "a/",
        ] {
            assert!(ArchiveLocation::new(root.container.clone(), bad.into()).is_err());
        }
        let location = Location::Archive(child);
        assert!(location.filesystem_path().is_none());
        assert!(location.capabilities().list && location.capabilities().read);
        assert!(!location.capabilities().filesystem && !location.capabilities().mutate);
    }
}
