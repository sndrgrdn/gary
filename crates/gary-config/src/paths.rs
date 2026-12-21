//! Parameterized filesystem layout for Gary (zero ambient environment reads).

use std::path::{Path, PathBuf};

/// Explicit filesystem roots injected from the process boundary (`crates/gary`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GaryPaths {
    pub config_dir: PathBuf,
    pub support_dir: PathBuf,
    pub socket_path: PathBuf,
    pub log_path: PathBuf,
}

impl GaryPaths {
    /// Builds standard paths under explicit `config_dir`, `support_dir`, `socket_path`, and `log_path`.
    #[must_use]
    pub fn new(
        config_dir: PathBuf,
        support_dir: PathBuf,
        socket_path: PathBuf,
        log_path: PathBuf,
    ) -> Self {
        Self {
            config_dir,
            support_dir,
            socket_path,
            log_path,
        }
    }

    /// Builds an isolated path bundle inside a temporary root directory (for tests and isolated runs).
    #[must_use]
    pub fn under_root(root: &Path) -> Self {
        Self {
            config_dir: root.join("config"),
            support_dir: root.join("support"),
            socket_path: root.join("gary.sock"),
            log_path: root.join("gary.log"),
        }
    }

    #[must_use]
    pub fn shell_config(&self) -> PathBuf {
        self.config_dir.join("shell.json")
    }

    #[must_use]
    pub fn theme_config(&self) -> PathBuf {
        self.config_dir.join("theme.json")
    }

    #[must_use]
    pub fn palette_config(&self) -> PathBuf {
        self.config_dir.join("palette.toml")
    }

    #[must_use]
    pub fn insets_file(&self) -> PathBuf {
        self.config_dir.join("insets.json")
    }

    #[must_use]
    pub fn user_plugins_dir(&self) -> PathBuf {
        self.config_dir.join("plugins")
    }

    #[must_use]
    pub fn packages_dir(&self) -> PathBuf {
        self.support_dir.join("packages")
    }

    #[must_use]
    pub fn storage_dir(&self) -> PathBuf {
        self.support_dir.join("storage")
    }

    /// App-managed directory for Wasmtime AOT compilation caches under `support_dir`.
    #[must_use]
    pub fn wasm_cache_dir(&self) -> PathBuf {
        self.support_dir.join("cache").join("wasm")
    }

    #[must_use]
    pub fn system_restore_file(&self) -> PathBuf {
        self.support_dir.join("system-restore.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_cache_dir_lives_under_support_dir() {
        let paths = GaryPaths::new(
            PathBuf::from("/tmp/gary-config"),
            PathBuf::from("/tmp/gary-support"),
            PathBuf::from("/tmp/gary.sock"),
            PathBuf::from("/tmp/gary.log"),
        );

        let cache_dir = paths.wasm_cache_dir();
        assert_eq!(cache_dir, PathBuf::from("/tmp/gary-support/cache/wasm"));
        assert!(cache_dir.starts_with(&paths.support_dir));
        assert!(!cache_dir.starts_with(&paths.config_dir));
    }
}
