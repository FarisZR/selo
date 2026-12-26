//! Mutes the default audio output while a paired phone is ringing, and restores
//! it once ringing ends — only if Selo was the one that muted it.

use std::{
    collections::HashSet, fs, io::ErrorKind, path::Path, process::Command, sync::Arc,
    time::Duration,
};

use anyhow::Result;
use selo_engine::{CallPhase, EndpointId};
use tokio::{sync::Mutex, task::JoinHandle};
use tracing::debug;

use crate::system;

const NO_CALL_MUTE_MARKER: &str = "no-call-mute";
const SAFETY_TIMEOUT: Duration = Duration::from_secs(90);

fn marker_path() -> std::path::PathBuf {
    system::config_dir().join(NO_CALL_MUTE_MARKER)
}

pub fn is_mute_on_call_enabled() -> bool {
    !marker_path().exists()
}

pub fn set_mute_on_call_enabled(enabled: bool) -> Result<()> {
    set_marker(&marker_path(), enabled)
}

fn set_marker(path: &Path, enabled: bool) -> Result<()> {
    if enabled {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    } else {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, b"")?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Wpctl,
    Pactl,
}

fn parse_wpctl_muted(stdout: &str) -> Option<bool> {
    if stdout.trim().is_empty() {
        return None;
    }
    Some(stdout.contains("[MUTED]"))
}

fn parse_pactl_muted(stdout: &str) -> Option<bool> {
    let lower = stdout.to_ascii_lowercase();
    if lower.contains("yes") {
        Some(true)
    } else if lower.contains("no") {
        Some(false)
    } else {
        None
    }
}

fn query_muted() -> Option<(Backend, bool)> {
    if let Ok(out) = Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .output()
        && out.status.success()
        && let Some(muted) = parse_wpctl_muted(&String::from_utf8_lossy(&out.stdout))
    {
        return Some((Backend::Wpctl, muted));
    }
    if let Ok(out) = Command::new("pactl")
        .args(["get-sink-mute", "@DEFAULT_SINK@"])
        .output()
        && out.status.success()
        && let Some(muted) = parse_pactl_muted(&String::from_utf8_lossy(&out.stdout))
    {
        return Some((Backend::Pactl, muted));
    }
    None
}

fn set_muted(backend: Backend, muted: bool) {
    let arg = if muted { "1" } else { "0" };
    let res = match backend {
        Backend::Wpctl => Command::new("wpctl")
            .args(["set-mute", "@DEFAULT_AUDIO_SINK@", arg])
            .output(),
        Backend::Pactl => Command::new("pactl")
            .args(["set-sink-mute", "@DEFAULT_SINK@", arg])
            .output(),
    };
    if let Err(e) = res {
        debug!("could not update sink mute state: {e}");
    }
}

#[derive(Default)]
struct MuterState {
    active: HashSet<(EndpointId, String)>,
    backend: Option<Backend>,
    muted_by_us: bool,
    safety_timer: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub struct CallMuter {
    state: Mutex<MuterState>,
}

impl CallMuter {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn on_call(self: &Arc<Self>, peer: EndpointId, id: String, phase: CallPhase) {
        match phase {
            CallPhase::Ringing => {
                let mut state = self.state.lock().await;
                state.active.insert((peer, id));
                if state.active.len() == 1 && !state.muted_by_us && is_mute_on_call_enabled() {
                    let result = tokio::task::spawn_blocking(|| {
                        let (backend, already_muted) = query_muted()?;
                        if already_muted {
                            return None;
                        }
                        set_muted(backend, true);
                        Some(backend)
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(backend) = result {
                        state.backend = Some(backend);
                        state.muted_by_us = true;
                    }
                }
                if let Some(timer) = state.safety_timer.take() {
                    timer.abort();
                }
                let this = self.clone();
                state.safety_timer = Some(tokio::spawn(async move {
                    tokio::time::sleep(SAFETY_TIMEOUT).await;
                    this.restore().await;
                }));
            }
            CallPhase::Ended => {
                let mut state = self.state.lock().await;
                state.active.remove(&(peer, id));
                if state.active.is_empty() {
                    Self::restore_locked(&mut state).await;
                }
            }
        }
    }

    pub async fn restore(&self) {
        let mut state = self.state.lock().await;
        Self::restore_locked(&mut state).await;
    }

    async fn restore_locked(state: &mut MuterState) {
        state.active.clear();
        if let Some(timer) = state.safety_timer.take() {
            timer.abort();
        }
        if state.muted_by_us {
            let backend = state.backend.take();
            state.muted_by_us = false;
            if let Some(backend) = backend {
                let _ = tokio::task::spawn_blocking(move || set_muted(backend, false)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wpctl_volume_output() {
        assert_eq!(parse_wpctl_muted("Volume: 0.78\n"), Some(false));
        assert_eq!(parse_wpctl_muted("Volume: 0.78 [MUTED]\n"), Some(true));
        assert_eq!(parse_wpctl_muted("  "), None);
    }

    #[test]
    fn parses_pactl_mute_output() {
        assert_eq!(parse_pactl_muted("Mute: no\n"), Some(false));
        assert_eq!(parse_pactl_muted("Mute: yes\n"), Some(true));
        assert_eq!(parse_pactl_muted("unexpected"), None);
    }

    #[test]
    fn toggles_no_call_mute_marker() {
        let dir = std::env::temp_dir().join(format!("selo-audio-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("selo/no-call-mute");
        assert!(!path.exists());
        set_marker(&path, false).unwrap();
        assert!(path.exists());
        set_marker(&path, true).unwrap();
        assert!(!path.exists());
        // Removing twice is harmless.
        set_marker(&path, true).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
