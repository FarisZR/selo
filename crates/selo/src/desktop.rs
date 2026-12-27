//! Shells and file managers load extensions on the host. Only link known
//! files from the active deployment so the links follow Flatpak updates.

use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};

const UUID: &str = "selo@fariszr.github.io";

pub const GNOME: [&str; 2] = [
    "gnome-shell/extensions/selo@fariszr.github.io",
    "nautilus-python/extensions/selo-nautilus.py",
];
pub const KDE: [&str; 2] = [
    "plasma/plasmoids/io.github.fariszr.Selo",
    "kio/servicemenus/io.github.fariszr.Selo.desktop",
];

fn deployment() -> Result<PathBuf> {
    let out = Command::new("flatpak")
        .args(["info", "--show-location", "io.github.fariszr.Selo//stable"])
        .output()
        .context("Could not find Flatpak")?;
    let path = Path::new(std::str::from_utf8(&out.stdout)?.trim_end());
    if !out.status.success() || !path.is_absolute() {
        bail!("Install the Selo Flatpak first.");
    }
    Ok(path.with_file_name("active").join("files/share"))
}

fn linked(files: [&str; 2], source: &Path, data: &Path) -> bool {
    files
        .iter()
        .all(|file| fs::read_link(data.join(file)).is_ok_and(|target| target == source.join(file)))
}

fn sync_links(files: [&str; 2], source: &Path, data: &Path, enabled: bool) -> Result<()> {
    let mut changes = Vec::new();
    for file in files {
        let target = source.join(file);
        let link = data.join(file);
        if enabled && !target.exists() {
            bail!("Update the Selo Flatpak first.");
        }
        match fs::read_link(&link) {
            Ok(path) if path == target => {
                if !enabled {
                    changes.push((target, link));
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if enabled {
                    changes.push((target, link));
                }
            }
            _ if enabled => bail!("Remove the old Selo desktop integration first."),
            _ => {}
        }
    }
    for (target, link) in changes {
        if enabled {
            fs::create_dir_all(link.parent().unwrap())?;
            symlink(target, link)?;
        } else {
            fs::remove_file(link)?;
        }
    }
    Ok(())
}

pub fn installed(files: [&str; 2]) -> bool {
    deployment().is_ok_and(|source| linked(files, &source, &crate::system::xdg_data_home()))
}

pub fn set_installed(files: [&str; 2], enabled: bool) -> Result<()> {
    let source = deployment()?;
    let data = crate::system::xdg_data_home();
    if files == GNOME && !enabled && linked(files, &source, &data) {
        let _ = Command::new("gnome-extensions")
            .args(["disable", UUID])
            .output();
    }
    sync_links(files, &source, &data, enabled)?;
    if files == GNOME && enabled {
        // A new extension may not be visible to Shell until the next login.
        let _ = Command::new("gnome-extensions")
            .args(["enable", UUID])
            .output();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_follow_updates_and_preserve_other_installs() {
        for files in [GNOME, KDE] {
            check_links(files);
        }
    }

    fn check_links(files: [&str; 2]) {
        let [extension, menu] = files;
        let root = std::env::temp_dir().join(format!("selo-desktop-{}", std::process::id()));
        let data = root.join("data");
        let source = root.join("active");
        for version in ["first", "second"] {
            let dir = root.join(version);
            fs::create_dir_all(dir.join(extension)).unwrap();
            fs::create_dir_all(dir.join(menu).parent().unwrap()).unwrap();
            fs::write(dir.join(menu), version).unwrap();
        }
        symlink(root.join("first"), &source).unwrap();
        sync_links(files, &source, &data, true).unwrap();
        sync_links(files, &source, &data, true).unwrap();
        assert!(linked(files, &source, &data));
        fs::remove_file(&source).unwrap();
        symlink(root.join("second"), &source).unwrap();
        assert_eq!(fs::read_to_string(data.join(menu)).unwrap(), "second");
        sync_links(files, &source, &data, false).unwrap();
        assert!(!data.join(extension).exists());
        fs::write(data.join(menu), "other").unwrap();
        assert!(sync_links(files, &source, &data, true).is_err());
        assert!(!data.join(extension).exists());
        sync_links(files, &source, &data, false).unwrap();
        assert_eq!(fs::read_to_string(data.join(menu)).unwrap(), "other");
        fs::remove_dir_all(root).unwrap();
    }
}
