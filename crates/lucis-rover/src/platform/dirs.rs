use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub(crate) struct AppDirs {
    pub config: Option<PathBuf>,
    /// Existing durable application data stays beside the configuration.
    pub data: Option<PathBuf>,
    pub cache: Option<PathBuf>,
}

impl AppDirs {
    pub fn discover() -> Self {
        let portable = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .filter(|dir| dir.join("portable.txt").is_file());
        Self::resolve(
            std::env::var_os("LUCIS_ROVER_CONFIG_DIR").map(PathBuf::from),
            portable,
            dirs::config_dir(),
            dirs::data_local_dir(),
        )
    }

    fn resolve(
        config_override: Option<PathBuf>,
        portable: Option<PathBuf>,
        roaming: Option<PathBuf>,
        local: Option<PathBuf>,
    ) -> Self {
        let cache = config_override
            .clone()
            .or_else(|| portable.clone())
            .or_else(|| local.map(|dir| dir.join("LucisRover")));
        let config = config_override
            .or(portable)
            .or_else(|| roaming.map(|dir| dir.join("LucisRover")));
        Self {
            data: config.clone(),
            config,
            cache,
        }
    }

    pub fn read_config(&self, name: &str) -> Option<String> {
        self.config
            .as_ref()
            .and_then(|dir| fs::read_to_string(dir.join(name)).ok())
    }

    pub fn write_config(&self, name: &str, contents: &str) -> std::io::Result<()> {
        let Some(dir) = &self.config else {
            return Ok(());
        };
        fs::create_dir_all(dir)?;
        let file = dir.join(name);
        let tmp = dir.join(format!("{name}.tmp"));
        fs::write(&tmp, contents)?;
        fs::rename(&tmp, &file)
    }

    /// The bundled tools are beside the exe or above a versioned `app\<version>` directory.
    pub fn bundled_tools() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        [Some(dir), dir.parent().and_then(Path::parent)]
            .into_iter()
            .flatten()
            .map(|dir| dir.join("tools"))
            .find(|dir| dir.is_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_data_locations_are_preserved() {
        let dirs = AppDirs::resolve(
            None,
            None,
            Some(r"C:\roaming".into()),
            Some(r"C:\local".into()),
        );
        assert_eq!(dirs.config, Some(r"C:\roaming\LucisRover".into()));
        assert_eq!(dirs.data, dirs.config);
        assert_eq!(dirs.cache, Some(r"C:\local\LucisRover".into()));
    }

    #[test]
    fn test_override_takes_priority_over_portable_and_installed_roots() {
        let dirs = AppDirs::resolve(
            Some(r"D:\test".into()),
            Some(r"E:\portable".into()),
            Some(r"C:\roaming".into()),
            Some(r"C:\local".into()),
        );
        assert_eq!(dirs.config, Some(r"D:\test".into()));
        assert_eq!(dirs.data, dirs.config);
        assert_eq!(dirs.cache, dirs.config);
    }

    #[test]
    fn portable_configuration_stays_beside_the_executable() {
        let dirs = AppDirs::resolve(
            None,
            Some(r"E:\portable".into()),
            Some(r"C:\roaming".into()),
            Some(r"C:\local".into()),
        );
        assert_eq!(dirs.config, Some(r"E:\portable".into()));
        assert_eq!(dirs.data, dirs.config);
        assert_eq!(dirs.cache, dirs.config);
        let without_profile = AppDirs::resolve(None, Some(r"E:\portable".into()), None, None);
        assert_eq!(without_profile.cache, Some(r"E:\portable".into()));
    }
}
