use std::path::PathBuf;

/// Locations of Orchestre's own folders.
#[derive(Debug, Clone)]
pub struct Homes {
    pub roaming: PathBuf,
    pub local: PathBuf,
}

impl Homes {
    pub fn config_file(&self) -> PathBuf {
        self.roaming.join("config.toml")
    }
    pub fn prices_file(&self) -> PathBuf {
        self.roaming.join("prices.toml")
    }
    pub fn trusted_file(&self) -> PathBuf {
        self.roaming.join("trusted-folders.json")
    }
    pub fn sessions_dir(&self) -> PathBuf {
        self.local.join("sessions")
    }
    pub fn locks_dir(&self) -> PathBuf {
        self.local.join("locks")
    }
}

/// Default homes. Tests override them with `ORCHESTRE_HOME`.
pub fn default_homes() -> Homes {
    if let Some(root) = std::env::var_os("ORCHESTRE_HOME") {
        let root = PathBuf::from(root);
        return Homes {
            roaming: root.join("Roaming"),
            local: root.join("Local"),
        };
    }
    #[cfg(windows)]
    {
        let roaming = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Orchestre"));
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Orchestre"));
        Homes {
            roaming: roaming.join("Orchestre"),
            local: local.join("Orchestre"),
        }
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        Homes {
            roaming: home.join(".config").join("Orchestre"),
            local: home.join(".local").join("share").join("Orchestre"),
        }
    }
}
