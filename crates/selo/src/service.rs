//! Enable, disable, inspect, and set up the `selo.service` systemd user unit.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use anyhow::{Result, bail};
use clap::Subcommand;

use crate::{desktop, system};

const UNIT: &str = "selo.service";
const DISABLED_MARKER: &str = "service-disabled";

#[derive(Subcommand)]
pub enum Action {
    /// Enable and start the background service
    Enable,
    /// Stop and disable the background service
    Disable,
    /// Show whether the background service is enabled and running
    Status,
    #[command(hide = true)]
    Control,
    /// Set up and start the background service unless the user disabled it
    #[command(hide = true)]
    Setup {
        #[arg(long)]
        quiet: bool,
    },
    /// Stop and disable the background service without changing user preference
    #[command(hide = true)]
    Teardown {
        #[arg(long)]
        quiet: bool,
    },
}

fn disabled_marker() -> PathBuf {
    system::config_dir().join(DISABLED_MARKER)
}

fn unit_path() -> PathBuf {
    system::xdg_config_home().join("systemd/user").join(UNIT)
}

pub fn is_disabled() -> bool {
    disabled_marker().exists()
}

fn set_disabled(path: &Path, disabled: bool) -> Result<()> {
    if disabled {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, b"")?;
    } else {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum SetupPlan {
    SkipDisabled,
    EnableAndStart,
    EnableAndRestart,
}

fn plan_setup(disabled: bool, active: bool) -> SetupPlan {
    if disabled {
        SetupPlan::SkipDisabled
    } else if active {
        SetupPlan::EnableAndRestart
    } else {
        SetupPlan::EnableAndStart
    }
}

fn format_status(disabled: bool, installed: bool, enabled: bool, active: bool) -> &'static str {
    if disabled {
        if active {
            "Background service: disabled (running)"
        } else {
            "Background service: disabled"
        }
    } else if !installed && !active {
        "Background service: not installed"
    } else if active && enabled {
        "Background service: enabled (running)"
    } else if active {
        "Background service: running (not enabled at login)"
    } else if enabled {
        "Background service: enabled (stopped)"
    } else {
        "Background service: stopped"
    }
}

enum Ctl {
    Ran(Output),
    Unavailable(String),
}

fn systemctl(args: &[&str]) -> Ctl {
    match Command::new("systemctl").arg("--user").args(args).output() {
        Ok(out) => Ctl::Ran(out),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Ctl::Unavailable("systemctl is not installed".into())
        }
        Err(e) => Ctl::Unavailable(e.to_string()),
    }
}

fn output_text(out: &Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    if !stderr.is_empty() {
        return stderr;
    }
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn no_user_systemd(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    lower.contains("failed to connect to bus")
        || lower.contains("no medium found")
        || lower.contains("system has not been booted with systemd")
        || lower.contains("unable to contact systemd")
        || lower.contains("no such file or directory")
}

fn unit_missing_error(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    lower.contains("not loaded")
        || lower.contains("does not exist")
        || lower.contains("no such file or directory")
        || lower.contains("not found")
}

fn unit_installed() -> bool {
    if unit_path().exists() {
        return true;
    }
    matches!(systemctl(&["cat", UNIT]), Ctl::Ran(out) if out.status.success())
}

fn query_flag(args: &[&str], expected: &str) -> bool {
    match systemctl(args) {
        Ctl::Ran(out) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).trim() == expected
        }
        _ => false,
    }
}

fn is_active() -> bool {
    matches!(systemctl(&["is-active", "--quiet", UNIT]), Ctl::Ran(out) if out.status.success())
}

pub async fn run(action: Action) -> Result<()> {
    match action {
        Action::Control => control().await,
        Action::Enable => enable(),
        Action::Disable => disable(),
        Action::Status => status(),
        Action::Setup { quiet } => setup(quiet),
        Action::Teardown { quiet } => teardown(quiet),
    }
}

// The window must be able to turn the daemon back on even when it is
// disabled. D-Bus starts this short-lived helper independently of selo.service.
struct Control;

#[zbus::interface(name = "io.github.fariszr.Selo.Control1")]
impl Control {
    fn get_status(&self) -> (bool, bool, bool, bool) {
        service_status()
    }

    fn set_enabled(&mut self, enabled: bool) -> zbus::fdo::Result<()> {
        let result = if enabled { enable() } else { disable() };
        result.map_err(|e| zbus::fdo::Error::Failed(e.to_string()))
    }

    fn gnome_installed(&self) -> bool {
        desktop::installed(desktop::GNOME)
    }

    fn set_gnome_installed(&mut self, enabled: bool) -> zbus::fdo::Result<()> {
        desktop::set_installed(desktop::GNOME, enabled)
            .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))
    }

    fn kde_installed(&self) -> bool {
        desktop::installed(desktop::KDE)
    }

    fn set_kde_installed(&mut self, enabled: bool) -> zbus::fdo::Result<()> {
        desktop::set_installed(desktop::KDE, enabled)
            .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))
    }
}

async fn control() -> Result<()> {
    let bus = crate::bus::session_builder()
        .serve_at(crate::bus::PATH, Control)
        .name("io.github.fariszr.Selo.Control")
        .build()
        .await?;
    let idle = std::time::Duration::from_secs(10);
    while tokio::time::timeout(idle, bus.monitor_activity())
        .await
        .is_ok()
    {}
    bus.graceful_shutdown().await;
    Ok(())
}

fn enable() -> Result<()> {
    set_disabled(&disabled_marker(), false)?;
    if !unit_installed() {
        bail!("Selo service is not installed. Reinstall selo-cli or run ./linux/install.sh --cli.");
    }
    match systemctl(&["daemon-reload"]) {
        Ctl::Ran(out) if out.status.success() => {}
        Ctl::Ran(out) => bail!("{}", output_text(&out)),
        Ctl::Unavailable(msg) => bail!("{msg}"),
    }
    match systemctl(&["enable", "--now", UNIT]) {
        Ctl::Ran(out) if out.status.success() => {}
        Ctl::Ran(out) => bail!("{}", output_text(&out)),
        Ctl::Unavailable(msg) => bail!("{msg}"),
    }
    println!("Background service enabled");
    Ok(())
}

fn disable() -> Result<()> {
    // Persist the preference first so it sticks even in containers without systemd.
    set_disabled(&disabled_marker(), true)?;
    stop_and_disable(false)?;
    println!("Background service disabled");
    Ok(())
}

fn stop_and_disable(allow_all_errors: bool) -> Result<()> {
    match systemctl(&["stop", UNIT]) {
        Ctl::Ran(out) if out.status.success() => {}
        Ctl::Ran(out) => {
            let msg = output_text(&out);
            if !allow_all_errors && !no_user_systemd(&msg) && !unit_missing_error(&msg) {
                bail!("{msg}");
            }
        }
        Ctl::Unavailable(_) => return Ok(()),
    }
    match systemctl(&["disable", UNIT]) {
        Ctl::Ran(out) if out.status.success() => {}
        Ctl::Ran(out) => {
            let msg = output_text(&out);
            if !allow_all_errors && !no_user_systemd(&msg) && !unit_missing_error(&msg) {
                bail!("{msg}");
            }
        }
        Ctl::Unavailable(_) => return Ok(()),
    }
    Ok(())
}

fn service_status() -> (bool, bool, bool, bool) {
    let disabled = is_disabled();
    let installed = unit_installed();
    let enabled = query_flag(&["is-enabled", UNIT], "enabled");
    let active = is_active();
    (disabled, installed, enabled, active)
}

fn status() -> Result<()> {
    let (disabled, installed, enabled, active) = service_status();
    println!("{}", format_status(disabled, installed, enabled, active));
    Ok(())
}

fn setup(quiet: bool) -> Result<()> {
    match systemctl(&["daemon-reload"]) {
        Ctl::Ran(out) if out.status.success() => {}
        Ctl::Ran(out) => {
            let msg = output_text(&out);
            if quiet || no_user_systemd(&msg) {
                return Ok(());
            }
            bail!("{msg}");
        }
        Ctl::Unavailable(msg) => {
            if quiet {
                return Ok(());
            }
            bail!("{msg}");
        }
    }

    match plan_setup(is_disabled(), is_active()) {
        SetupPlan::SkipDisabled => return Ok(()),
        SetupPlan::EnableAndStart => {
            if !run_setup_step(&["enable", UNIT], quiet)? {
                return Ok(());
            }
            if !run_setup_step(&["start", UNIT], quiet)? {
                return Ok(());
            }
        }
        SetupPlan::EnableAndRestart => {
            if !run_setup_step(&["enable", UNIT], quiet)? {
                return Ok(());
            }
            if !run_setup_step(&["restart", UNIT], quiet)? {
                return Ok(());
            }
        }
    }
    if !quiet {
        println!("Background service enabled");
    }
    Ok(())
}

fn run_setup_step(args: &[&str], quiet: bool) -> Result<bool> {
    match systemctl(args) {
        Ctl::Ran(out) if out.status.success() => Ok(true),
        Ctl::Ran(out) => {
            let msg = output_text(&out);
            if quiet || no_user_systemd(&msg) {
                return Ok(false);
            }
            bail!("{msg}");
        }
        Ctl::Unavailable(msg) => {
            if quiet {
                return Ok(false);
            }
            bail!("{msg}");
        }
    }
}

fn teardown(_quiet: bool) -> Result<()> {
    let _ = stop_and_disable(true);
    let _ = systemctl(&["daemon-reload"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SetupPlan, format_status, plan_setup, set_disabled};

    #[test]
    fn disabled_marker_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("selo-service-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let marker = dir.join("selo/service-disabled");

        assert!(!marker.exists());
        set_disabled(&marker, false).unwrap();
        assert!(!marker.exists());

        set_disabled(&marker, true).unwrap();
        assert!(marker.exists());
        set_disabled(&marker, true).unwrap();
        assert!(marker.exists());

        set_disabled(&marker, false).unwrap();
        assert!(!marker.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plans_setup_respecting_disabled_and_active() {
        assert_eq!(plan_setup(true, false), SetupPlan::SkipDisabled);
        assert_eq!(plan_setup(true, true), SetupPlan::SkipDisabled);
        assert_eq!(plan_setup(false, false), SetupPlan::EnableAndStart);
        assert_eq!(plan_setup(false, true), SetupPlan::EnableAndRestart);
    }

    #[test]
    fn formats_status_lines() {
        assert_eq!(
            format_status(true, true, false, false),
            "Background service: disabled"
        );
        assert_eq!(
            format_status(true, true, false, true),
            "Background service: disabled (running)"
        );
        assert_eq!(
            format_status(false, false, false, false),
            "Background service: not installed"
        );
        assert_eq!(
            format_status(false, true, true, true),
            "Background service: enabled (running)"
        );
        assert_eq!(
            format_status(false, true, true, false),
            "Background service: enabled (stopped)"
        );
        assert_eq!(
            format_status(false, true, false, true),
            "Background service: running (not enabled at login)"
        );
        assert_eq!(
            format_status(false, true, false, false),
            "Background service: stopped"
        );
    }
}
