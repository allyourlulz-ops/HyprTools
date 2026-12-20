//! Filesystem locations.
//!
//! Every path is derived from the XDG environment, with `HTLX_*_DIR` overrides
//! so that tests and the `install.sh --prefix` smoke test never touch the real
//! user configuration.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

fn config_home() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// `$XDG_CONFIG_HOME`, for files that belong to other programs (systemd units).
pub fn config_home_dir() -> PathBuf {
    config_home()
}

/// `$XDG_CONFIG_HOME/htlx`
pub fn config_dir() -> PathBuf {
    env_path("HTLX_CONFIG_DIR").unwrap_or_else(|| config_home().join("htlx"))
}

/// `$XDG_CONFIG_HOME/htlx/config.toml`
pub fn config_file() -> PathBuf {
    config_dir().join("config.toml")
}

/// `$XDG_CONFIG_HOME/hypr` — where Hyprland reads its configuration from.
pub fn hypr_dir() -> PathBuf {
    env_path("HTLX_HYPR_DIR").unwrap_or_else(|| config_home().join("hypr"))
}

/// The generated keybind fragment Hyprland sources.
pub fn hypr_snippet() -> PathBuf {
    hypr_dir().join("htlx.conf")
}

/// `$XDG_RUNTIME_DIR/htlx`, created with mode 0700 on first use.
pub fn runtime_dir() -> PathBuf {
    let dir = env_path("HTLX_RUNTIME_DIR").unwrap_or_else(|| {
        match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(xdg) if !xdg.is_empty() => PathBuf::from(xdg).join("htlx"),
            // Falling back to /tmp is not ideal, but a daemon that refuses to
            // start because XDG_RUNTIME_DIR is unset is worse.
            _ => PathBuf::from(format!("/tmp/htlx-{}", uid())),
        }
    });
    let _ = ensure_private_dir(&dir);
    dir
}

/// The daemon's unix socket.
pub fn socket_path() -> PathBuf {
    runtime_dir().join("daemon.sock")
}

/// `$XDG_CACHE_HOME/htlx` — captures, thumbnails, OCR scratch files.
pub fn cache_dir() -> PathBuf {
    let dir = env_path("HTLX_CACHE_DIR").unwrap_or_else(|| {
        dirs::cache_dir()
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("htlx")
    });
    let _ = fs::create_dir_all(&dir);
    dir
}

/// `$XDG_DATA_HOME/htlx` — what has to survive a reboot: the clipboard
/// history and anything else the user expects to still be there.
pub fn data_dir() -> PathBuf {
    let dir = env_path("HTLX_DATA_DIR").unwrap_or_else(|| {
        dirs::data_dir()
            .unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("/tmp"))
                    .join(".local/share")
            })
            .join("htlx")
    });
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Where screenshots, ruler grabs and recordings are written.
pub fn pictures_dir() -> PathBuf {
    if let Some(p) = env_path("HTLX_PICTURES_DIR") {
        return p;
    }
    match dirs::picture_dir() {
        Some(p) => p.join("HTLX"),
        None => dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Pictures/HTLX"),
    }
}

pub fn uid() -> u32 {
    // SAFETY: getuid is always safe to call and has no preconditions.
    unsafe { libc::getuid() }
}

pub fn ensure_private_dir(dir: &PathBuf) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("securing {}", dir.display()))?;
    Ok(())
}

/// Path of a temporary file inside the cache directory.
pub fn cache_file(name: &str) -> PathBuf {
    cache_dir().join(name)
}
