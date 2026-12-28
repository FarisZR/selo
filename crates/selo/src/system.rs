//! What this computer is called, what it is, and where things go.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use selo_engine::DeviceKind;

fn home() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into())
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(fallback))
}

pub fn xdg_config_home() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}

pub fn config_dir() -> PathBuf {
    xdg_config_home().join("selo")
}

pub fn xdg_data_home() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

pub fn set_marker(path: &Path, present: bool) -> std::io::Result<()> {
    if present {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, b"")?;
    } else {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Left once a shell has offered to put images on the clipboard. It does so
/// at every login, but the other devices should not hear about each of those.
pub fn takes_images() -> PathBuf {
    config_dir().join("clipboard-images")
}

pub fn data_dir() -> PathBuf {
    xdg_data_home().join("selo")
}

pub fn download_dir() -> PathBuf {
    if let Some(dir) = env::var_os("SELO_DOWNLOAD_DIR") {
        return dir.into();
    }
    let dirs = fs::read_to_string(xdg("XDG_CONFIG_HOME", ".config").join("user-dirs.dirs"));
    dirs.ok()
        .and_then(|text| {
            let line = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
            let value = line.trim_matches('"');
            Some(match value.strip_prefix("$HOME/") {
                Some(rest) => home().join(rest),
                None => value.into(),
            })
        })
        .filter(|p: &PathBuf| p.is_absolute())
        .unwrap_or_else(|| home().join("Downloads"))
}

/// Whether someone can log in to a desktop here, going by what is installed:
/// this service can start long before the desktop does.
pub fn has_desktop() -> bool {
    let dirs = env::var("XDG_DATA_DIRS").unwrap_or_default();
    dirs.split(':')
        .chain(["/usr/local/share", "/usr/share"])
        .filter(|dir| !dir.is_empty())
        .flat_map(|dir| ["wayland-sessions", "xsessions"].map(|kind| Path::new(dir).join(kind)))
        .any(|dir| fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some()))
}

pub fn device_name() -> String {
    let pretty = fs::read_to_string("/etc/machine-info")
        .ok()
        .and_then(|text| {
            let line = text
                .lines()
                .find_map(|l| l.strip_prefix("PRETTY_HOSTNAME="))?;
            Some(line.trim_matches('"').to_owned())
        });
    pretty
        .or_else(|| fs::read_to_string("/proc/sys/kernel/hostname").ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Linux".into())
}

/// From the SMBIOS chassis type.
pub fn device_kind() -> DeviceKind {
    let chassis = fs::read_to_string("/sys/class/dmi/id/chassis_type");
    match chassis.ok().and_then(|s| s.trim().parse::<u8>().ok()) {
        Some(8..=10 | 14 | 31 | 32) => DeviceKind::Laptop,
        Some(11) => DeviceKind::Phone,
        Some(30) => DeviceKind::Tablet,
        _ => DeviceKind::Desktop,
    }
}
