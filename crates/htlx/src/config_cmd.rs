//! `htlx config export` and `htlx config import`.

use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};

use htlx_core::config::Config;
use htlx_core::{ipc, paths};
use htlx_hypr::binds;

/// Write the current configuration to `destination`, refusing to overwrite an
/// existing file unless `force` is passed.
pub fn export(destination: &Path, force: bool) -> Result<()> {
    // Loading first creates a missing config.toml from defaults.
    let _ = Config::load();
    export_file(&paths::config_file(), destination, force)
}

/// Replace the configuration with `source`, then reinstall keybinds and reload
/// the daemon. Nothing is replaced unless the file is a valid configuration.
pub fn import(source: &Path) -> Result<()> {
    let imported = read_import(source)?;
    let current = paths::config_file();
    replace_config(&current, &imported, |config| {
        binds::install(config)?;
        if ipc::is_running() {
            let _ = ipc::call("reload", serde_json::Value::Null);
        }
        Ok(())
    })
}

fn export_file(current: &Path, destination: &Path, force: bool) -> Result<()> {
    if destination.exists() && !force {
        bail!(
            "{} already exists; pass --force to overwrite it",
            destination.display()
        );
    }
    let bytes = fs::read(current).with_context(|| format!("reading {}", current.display()))?;
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
    }
    fs::write(destination, bytes)
        .with_context(|| format!("writing {}", destination.display()))?;
    Ok(())
}

fn read_import(source: &Path) -> Result<Config> {
    let imported = Config::load_from(source)?;
    let issues = binds::check(&imported);
    if !issues.is_empty() {
        let detail = issues
            .iter()
            .map(|issue| format!("  {}: {} ({})", issue.module, issue.shortcut, issue.problem))
            .collect::<Vec<_>>()
            .join("\n");
        bail!("the imported configuration has shortcut problems:\n{detail}");
    }
    Ok(imported)
}

fn replace_config<F>(current: &Path, imported: &Config, apply: F) -> Result<()>
where
    F: FnOnce(&Config) -> Result<()>,
{
    let previous = fs::read(current).ok();
    imported.save_to(current)?;
    if let Err(err) = apply(imported) {
        match &previous {
            Some(bytes) => {
                if let Err(restore) = fs::write(current, bytes) {
                    eprintln!(
                        "htlx: could not restore {}: {restore}",
                        current.display()
                    );
                }
            }
            None => {
                let _ = fs::remove_file(current);
            }
        }
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "htlx-config-cmd-{}-{}-{}",
            std::process::id(),
            htlx_core::util::timestamp(),
            name
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn export_refuses_to_overwrite_without_force() {
        let dir = temp_dir("overwrite");
        let current = dir.join("config.toml");
        let destination = dir.join("backup.toml");
        Config::with_defaults().save_to(&current).unwrap();
        fs::write(&destination, "keep me").unwrap();

        let err = export_file(&current, &destination, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(fs::read_to_string(&destination).unwrap(), "keep me");

        export_file(&current, &destination, true).unwrap();
        assert_eq!(
            fs::read(&destination).unwrap(),
            fs::read(&current).unwrap()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_and_import_round_trip() {
        let dir = temp_dir("round-trip");
        let current = dir.join("config.toml");
        let backup = dir.join("backup.toml");

        let mut config = Config::with_defaults();
        config.set_shortcut("awake", "SUPER SHIFT, W");
        config.save_to(&current).unwrap();
        export_file(&current, &backup, false).unwrap();

        let mut changed = Config::with_defaults();
        changed.set_enabled("awake", false);
        changed.set_shortcut("awake", "SUPER, A");
        changed.save_to(&current).unwrap();

        let imported = read_import(&backup).unwrap();
        replace_config(&current, &imported, |config| {
            assert_eq!(config.shortcut("awake"), "SUPER SHIFT, W");
            Ok(())
        })
        .unwrap();
        let restored = Config::load_from(&current).unwrap();
        assert_eq!(restored.shortcut("awake"), "SUPER SHIFT, W");
        assert!(restored.enabled("awake"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_file_leaves_the_existing_configuration_untouched() {
        let dir = temp_dir("invalid");
        let current = dir.join("config.toml");
        let bad = dir.join("bad.toml");
        let original = Config::with_defaults().to_toml().unwrap();
        fs::write(&current, &original).unwrap();
        fs::write(&bad, "[modules.awake\nenabled = tru").unwrap();

        assert!(read_import(&bad).is_err());
        assert_eq!(fs::read_to_string(&current).unwrap(), original);

        let missing = dir.join("missing.toml");
        assert!(read_import(&missing).is_err());
        assert_eq!(fs::read_to_string(&current).unwrap(), original);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_shortcuts_in_the_import_are_refused() {
        let dir = temp_dir("shortcuts");
        let source = dir.join("source.toml");
        let mut config = Config::with_defaults();
        config.set_shortcut("awake", "garbage");
        config.save_to(&source).unwrap();
        let err = read_import(&source).unwrap_err().to_string();
        assert!(err.contains("awake"), "{err}");
        assert!(err.contains("garbage"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_apply_restores_the_previous_configuration() {
        let dir = temp_dir("rollback");
        let current = dir.join("config.toml");
        let source = dir.join("source.toml");
        let original = Config::with_defaults().to_toml().unwrap();
        fs::write(&current, &original).unwrap();
        let mut imported = Config::with_defaults();
        imported.set_shortcut("awake", "SUPER SHIFT, W");
        imported.save_to(&source).unwrap();
        let imported = read_import(&source).unwrap();

        let err = replace_config(&current, &imported, |_| anyhow::bail!("keybinds failed"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("keybinds failed"), "{err}");
        assert_eq!(fs::read_to_string(&current).unwrap(), original);
        let _ = fs::remove_dir_all(&dir);
    }
}
