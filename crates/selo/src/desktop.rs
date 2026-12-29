//! Shells and file managers load extensions on the host. Only link known
//! files from the active deployment so the links follow Flatpak updates.

use crate::i18n::{message, tr};
use std::{
    env, fs,
    io::ErrorKind,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use inotify::{Inotify, WatchMask};
use zbus::{Connection, fdo::DBusProxy};

use crate::{bus, notify::Notifier, system};

const UUID: &str = "selo@fariszr.github.io";
const GNOME_PENDING: &str = "gnome-enable-pending";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {
    Gnome,
    Kde,
}

impl Desktop {
    fn files(self) -> [&'static str; 2] {
        match self {
            Self::Gnome => [
                "gnome-shell/extensions/selo@fariszr.github.io",
                "nautilus-python/extensions/selo-nautilus.py",
            ],
            Self::Kde => [
                "plasma/plasmoids/io.github.fariszr.Selo",
                "kio/servicemenus/io.github.fariszr.Selo.desktop",
            ],
        }
    }

    fn disabled_marker(self) -> PathBuf {
        system::config_dir().join(match self {
            Self::Gnome => "gnome-disabled",
            Self::Kde => "kde-disabled",
        })
    }

    fn pending_notice(self) -> PathBuf {
        system::config_dir().join(match self {
            Self::Gnome => "gnome-setup-notice",
            Self::Kde => "kde-setup-notice",
        })
    }

    fn notice(self, package: &str) -> String {
        match self {
            Self::Gnome if !package.is_empty() => format!(
                "{}\n{}",
                message("Install {0} for the Files menu.", package),
                tr("If Selo doesn’t appear, log out and back in.")
            ),
            Self::Gnome => {
                tr("If Selo is missing from Quick Settings or Files, log out and back in.").into()
            }
            Self::Kde => {
                tr("If Selo is missing from the system tray or Dolphin, log out and back in.")
                    .into()
            }
        }
    }

    fn detect(session: &str) -> Option<Self> {
        session
            .split(':')
            .find_map(|name| match name.trim().to_ascii_lowercase().as_str() {
                "gnome" | "gnome-classic" => Some(Self::Gnome),
                "kde" | "plasma" | "plasmawayland" | "plasmax11" => Some(Self::Kde),
                _ => None,
            })
    }
}

// Check on the host. The GTK app sees the libraries in the Flatpak runtime.
pub fn missing_files_package() -> &'static str {
    if has_nautilus_python(Path::new("/usr")) {
        return "";
    }
    files_package(&fs::read_to_string("/etc/os-release").unwrap_or_default())
}

fn has_nautilus_python(usr: &Path) -> bool {
    let plugin = "nautilus/extensions-4/libnautilus-python.so";
    let multiarch = format!("lib/{}-linux-gnu", env::consts::ARCH);
    ["lib", "lib64", "local/lib", "local/lib64", &multiarch]
        .iter()
        .any(|dir| usr.join(dir).join(plugin).is_file())
}

fn files_package(release: &str) -> &'static str {
    for line in release.lines() {
        if let Some(("ID" | "ID_LIKE", value)) = line.split_once('=') {
            for id in value.trim_matches(['"', '\'']).split_whitespace() {
                match id {
                    "debian" | "ubuntu" => return "python3-nautilus",
                    "suse" | "opensuse" => return "python-nautilus-common-files",
                    _ => {}
                }
            }
        }
    }
    "nautilus-python"
}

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

impl Desktop {
    pub fn installed(self) -> bool {
        deployment().is_ok_and(|source| linked(self.files(), &source, &system::xdg_data_home()))
    }

    pub fn set_installed(self, enabled: bool) -> Result<()> {
        self.apply(&deployment()?, enabled)?;
        system::set_marker(&self.disabled_marker(), !enabled)?;
        system::set_marker(&self.pending_notice(), false)?;
        Ok(())
    }

    fn apply(self, source: &Path, enabled: bool) -> Result<()> {
        let data = system::xdg_data_home();
        let files = self.files();
        if self == Self::Gnome && !enabled && linked(files, source, &data) {
            let _ = Command::new("gnome-extensions")
                .args(["disable", UUID])
                .output();
        }
        sync_links(files, source, &data, enabled)?;
        if self == Self::Gnome {
            enable_gnome(enabled)?;
        }
        Ok(())
    }
}

fn enable_gnome(enabled: bool) -> std::io::Result<()> {
    // Shell can reject a newly linked extension until the next login. Retry
    // only that pending request, never undo a later choice in Extensions.
    let pending = system::config_dir().join(GNOME_PENDING);
    let retry = enabled
        && !Command::new("gnome-extensions")
            .args(["enable", UUID])
            .output()
            .is_ok_and(|out| out.status.success());
    system::set_marker(&pending, retry)
}

pub fn ensure_desktop(session: &str) -> Result<String> {
    let Some(desktop) = Desktop::detect(session) else {
        return Ok(String::new());
    };
    if desktop.disabled_marker().try_exists()? {
        return Ok(String::new());
    }
    let source = deployment()?;
    let newly_linked = !linked(desktop.files(), &source, &system::xdg_data_home());
    if newly_linked {
        desktop.apply(&source, true)?;
    } else if desktop == Desktop::Gnome && system::config_dir().join(GNOME_PENDING).exists() {
        enable_gnome(true)?;
    }
    if !newly_linked && !desktop.pending_notice().exists() {
        return Ok(String::new());
    }
    system::set_marker(&desktop.pending_notice(), false)?;
    let package = if desktop == Desktop::Gnome {
        missing_files_package()
    } else {
        ""
    };
    Ok(desktop.notice(package))
}

// User services can start before the graphical session, or survive a logout.
// The shell's bus name tracks the actual session in both cases.
pub async fn watch(bus: Connection, notifier: &Notifier) -> Result<()> {
    let dbus = DBusProxy::new(&bus).await?;
    const GNOME: &str = "org.gnome.Shell";
    const PLASMA: &str = "org.kde.plasmashell";
    let gnome = dbus
        .receive_name_owner_changed_with_args(&[(0, GNOME)])
        .await?;
    let plasma = dbus
        .receive_name_owner_changed_with_args(&[(0, PLASMA)])
        .await?;
    let mut changes = futures_util::stream::select(gnome, plasma);
    let user = env::var_os("FLATPAK_USER_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| system::xdg_data_home().join("flatpak"));
    let roots = [user, PathBuf::from("/var/lib/flatpak")];
    loop {
        let session = if dbus.name_has_owner(GNOME.try_into()?).await? {
            Some("GNOME")
        } else if dbus.name_has_owner(PLASMA.try_into()?).await? {
            Some("KDE")
        } else {
            None
        };
        if let Some(session) = session {
            tokio::select! {
                Some(_) = changes.next() => continue,
                result = wait_for_install(&roots) => result?,
            }
            // Serialize automatic setup with opt-outs in Preferences.
            let setup = bus
                .call_method(
                    Some("io.github.fariszr.Selo.Control"),
                    bus::PATH,
                    Some("io.github.fariszr.Selo.Control1"),
                    "EnsureDesktop",
                    &(session,),
                )
                .await
                .and_then(|reply| reply.body().deserialize::<String>());
            match setup {
                Ok(notice) => {
                    // The notification service may not be ready at login.
                    // Leave the tip for the window in that case.
                    if !notice.is_empty()
                        && !notifier.desktop_setup(&notice).await
                        && let Some(desktop) = Desktop::detect(session)
                    {
                        system::set_marker(&desktop.pending_notice(), true)?;
                    }
                }
                Err(e) => tracing::warn!("Could not set up desktop integration: {e}"),
            }
        }
        if changes.next().await.is_none() {
            return Ok(());
        }
    }
}

async fn wait_for_install(roots: &[PathBuf]) -> Result<()> {
    let exported = format!("exports/share/applications/{}.desktop", bus::NAME);
    let create = WatchMask::CREATE | WatchMask::MOVED_TO;
    loop {
        let watch = Inotify::init()?;
        let mut watches = watch.watches();
        for dir in roots {
            // Before the first Flatpak installation only the parent may exist.
            if !dir.exists()
                && let Some(parent) = dir.parent()
            {
                let _ = watches.add(parent, create);
            }
            let _ = watches.add(dir, create | WatchMask::ATTRIB | WatchMask::MODIFY);
        }
        if roots.iter().any(|dir| dir.join(&exported).is_file()) {
            return Ok(());
        }
        // Flatpak touches .changed after committing an install. No polling.
        let mut events = watch.into_event_stream([0; 1024])?;
        while let Some(event) = events.next().await {
            let event = event?;
            if event.name.as_deref().is_some_and(|name| {
                name == ".changed" || roots.iter().any(|dir| dir.file_name() == Some(name))
            }) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_only_supported_sessions() {
        assert_eq!(Desktop::detect("ubuntu:GNOME"), Some(Desktop::Gnome));
        assert_eq!(Desktop::detect("GNOME-Classic:GNOME"), Some(Desktop::Gnome));
        assert_eq!(Desktop::detect("KDE"), Some(Desktop::Kde));
        assert_eq!(Desktop::detect("plasmawayland"), Some(Desktop::Kde));
        for session in ["", "XFCE", "X-Cinnamon", "GNOME-Flashback", "not-kde"] {
            assert_eq!(Desktop::detect(session), None);
        }
    }

    #[test]
    fn suggests_the_host_package_only_for_files() {
        assert_eq!(files_package("ID=ubuntu"), "python3-nautilus");
        assert_eq!(
            files_package("ID_LIKE=\"ubuntu debian\""),
            "python3-nautilus"
        );
        assert_eq!(files_package("ID=arch"), "nautilus-python");
        assert_eq!(files_package("ID=fedora"), "nautilus-python");
        let package = "python3-nautilus";
        assert!(Desktop::Gnome.notice(package).contains(package));
        assert!(!Desktop::Gnome.notice("").contains(package));
        assert!(!Desktop::Kde.notice(package).contains(package));
        for desktop in [Desktop::Gnome, Desktop::Kde] {
            assert!(desktop.notice("").contains("Selo"));
        }
    }

    #[test]
    fn finds_the_files_plugin_in_host_library_directories() {
        let usr = env::temp_dir().join(format!("selo-files-{}", std::process::id()));
        let multiarch = format!("lib/{}-linux-gnu", env::consts::ARCH);
        for dir in ["lib", "lib64", "local/lib", &multiarch] {
            let path = usr
                .join(dir)
                .join("nautilus/extensions-4/libnautilus-python.so");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            assert!(!has_nautilus_python(&usr));
            fs::write(&path, "").unwrap();
            assert!(has_nautilus_python(&usr));
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir_all(usr).unwrap();
    }

    #[tokio::test]
    async fn detects_new_flatpak_installations() {
        use std::time::Duration;
        let data = env::temp_dir().join(format!("selo-flatpak-{}", std::process::id()));
        let roots = [data.join("flatpak")];
        fs::create_dir_all(&data).unwrap();
        let apps = roots[0].join("exports/share/applications");
        let app = apps.join("io.github.fariszr.Selo.desktop");
        // Exercise both the first Flatpak install and a pre-existing repository.
        for _ in 0..2 {
            let start = wait_for_install(&roots);
            tokio::pin!(start);
            assert!(futures_util::poll!(&mut start).is_pending());
            fs::create_dir_all(&apps).unwrap();
            fs::write(&app, "").unwrap();
            fs::write(roots[0].join(".changed"), "").unwrap();
            tokio::time::timeout(Duration::from_secs(2), start)
                .await
                .unwrap()
                .unwrap();
            tokio::time::timeout(Duration::from_secs(2), wait_for_install(&roots))
                .await
                .unwrap()
                .unwrap();
            fs::remove_file(&app).unwrap();
        }
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn links_follow_updates_and_preserve_other_installs() {
        for desktop in [Desktop::Gnome, Desktop::Kde] {
            check_links(desktop.files());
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
