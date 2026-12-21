//! Resolve each root independently so capture only needs the state directory.
use std::{env, io, path::PathBuf};

#[derive(Clone, Copy)]
pub enum Root {
    State,
    Config,
    Data,
    Cache,
}

#[derive(Clone, Copy, PartialEq)]
enum Platform {
    Xdg,
    Mac,
    Windows,
}

impl Root {
    /// Resolve a local root without creating it.
    ///
    /// # Errors
    /// Reports missing absolute home directories and ambiguous macOS upgrades.
    pub fn resolve(self) -> io::Result<PathBuf> {
        let platform = if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Mac
        } else {
            Platform::Xdg
        };
        self.resolve_with(platform, |name| env::var_os(name).map(PathBuf::from))
    }

    fn resolve_with(
        self,
        platform: Platform,
        get: impl Fn(&str) -> Option<PathBuf>,
    ) -> io::Result<PathBuf> {
        let (variable, leaf, suffix) = match self {
            Self::State => ("XDG_STATE_HOME", "state", ".local/state"),
            Self::Data => ("XDG_DATA_HOME", "data", ".local/share"),
            Self::Config => ("XDG_CONFIG_HOME", "config", ".config"),
            Self::Cache => ("XDG_CACHE_HOME", "cache", ".cache"),
        };
        let absolute = |name: &str| get(name).filter(|p| p.is_absolute());
        let required = |name: &str| {
            absolute(name).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("set an absolute {name}"),
                )
            })
        };
        if platform == Platform::Windows {
            return if matches!(self, Self::Config) {
                Ok(required("APPDATA")?.join("Recursh"))
            } else {
                Ok(required("LOCALAPPDATA")?.join("Recursh").join(leaf))
            };
        }
        if let Some(base) = absolute(variable) {
            return Ok(base.join("recursh"));
        }
        let home = required("HOME")?;
        let legacy = home.join(suffix).join("recursh");
        if platform == Platform::Xdg {
            return Ok(legacy);
        }
        if matches!(self, Self::Cache) {
            return Ok(home.join("Library/Caches/Recursh"));
        }
        let native = home.join("Library/Application Support/Recursh").join(leaf);
        if matches!(self, Self::State) && has_state(&legacy)? {
            if has_state(&native)? {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "two Recursh installations found; choose a state root with XDG_STATE_HOME",
                ));
            }
            return Ok(legacy);
        }
        Ok(native)
    }
}

// An interrupted setup also needs attention before choosing another writer.
fn has_state(root: &std::path::Path) -> io::Result<bool> {
    for name in ["identity-v1", "head", "journal", "pending"] {
        if root.join(name).try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_overrides_are_independent_and_absolute() -> io::Result<()> {
        let base = env::current_dir()?;
        let get = |name: &str| match name {
            "HOME" => Some(base.clone()),
            "XDG_STATE_HOME" => Some(base.join("custom")),
            "XDG_DATA_HOME" => Some(PathBuf::from("relative")),
            _ => None,
        };
        for platform in [Platform::Xdg, Platform::Mac] {
            assert_eq!(
                Root::State.resolve_with(platform, get)?,
                base.join("custom/recursh")
            );
        }
        assert_eq!(
            Root::Data.resolve_with(Platform::Xdg, get)?,
            base.join(".local/share/recursh")
        );
        assert_eq!(
            Root::Cache.resolve_with(Platform::Mac, get)?,
            base.join("Library/Caches/Recursh")
        );
        assert!(Root::State.resolve_with(Platform::Xdg, |_| None).is_err());
        Ok(())
    }

    #[test]
    fn windows_keeps_private_state_out_of_roaming_config() -> io::Result<()> {
        let base = env::current_dir()?;
        let get = |name: &str| Some(base.join(name));
        assert_eq!(
            Root::Config.resolve_with(Platform::Windows, get)?,
            base.join("APPDATA/Recursh")
        );
        assert_eq!(
            Root::State.resolve_with(Platform::Windows, get)?,
            base.join("LOCALAPPDATA/Recursh/state")
        );
        Ok(())
    }

    #[test]
    fn mac_keeps_existing_state_and_rejects_conflicting_writers() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let get = |name: &str| (name == "HOME").then(|| dir.path().to_owned());
        let resolve = || Root::State.resolve_with(Platform::Mac, get);
        let native = dir.path().join("Library/Application Support/Recursh/state");
        let old = dir.path().join(".local/state/recursh");
        assert_eq!(resolve()?, native);
        for root in [&old, &native] {
            std::fs::create_dir_all(root)?;
            std::fs::write(root.join("identity-v1"), "synthetic")?;
            if root == &old {
                assert_eq!(resolve()?, old);
            }
        }
        assert!(resolve().is_err());
        Ok(())
    }
}
