//! Mutes the default audio output and pauses playing media while a paired phone
//! is ringing or in a call, and restores them once the call ends — only for
//! players and mute state that Selo changed.

use std::{
    collections::HashMap, fs, io::ErrorKind, path::Path, process::Command, sync::Arc,
    time::Duration,
};

use anyhow::Result;
use selo_engine::{CallPhase, EndpointId};
use tokio::{sync::Mutex, task::JoinHandle};
use tracing::{debug, info, warn};
use zbus::{Connection, OwnedVariant, fdo::DBusProxy};

use crate::system;

const NO_CALL_MUTE_MARKER: &str = "no-call-mute";
const RINGING_SAFETY_TIMEOUT: Duration = Duration::from_secs(90);
const TALKING_SAFETY_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const MPRIS_PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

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

fn safety_timeout(active: &HashMap<(EndpointId, String), CallPhase>) -> Duration {
    if active.values().any(|&phase| phase == CallPhase::Talking) {
        TALKING_SAFETY_TIMEOUT
    } else {
        RINGING_SAFETY_TIMEOUT
    }
}

async fn pause_playing_media(bus: &Connection) -> Vec<String> {
    let Ok(dbus) = DBusProxy::new(bus).await else {
        return Vec::new();
    };
    let Ok(names) = dbus.list_names().await else {
        return Vec::new();
    };
    let mut paused = Vec::new();
    for name in names {
        let name = name.as_str();
        if !name.starts_with(MPRIS_PREFIX) {
            continue;
        }
        let status = bus
            .call_method(
                Some(name),
                MPRIS_PATH,
                Some(PROPS_IFACE),
                "Get",
                &(MPRIS_PLAYER_IFACE, "PlaybackStatus"),
            )
            .await
            .ok()
            .and_then(|reply| reply.body().deserialize::<OwnedVariant>().ok())
            .and_then(|val| String::try_from(val).ok());
        if status.as_deref() != Some("Playing") {
            continue;
        }
        match bus
            .call_method(
                Some(name),
                MPRIS_PATH,
                Some(MPRIS_PLAYER_IFACE),
                "Pause",
                &(),
            )
            .await
        {
            Ok(_) => paused.push(name.to_owned()),
            Err(e) => debug!("could not pause {name}: {e}"),
        }
    }
    paused
}

async fn resume_media(bus: &Connection, players: Vec<String>) {
    for name in players {
        if let Err(e) = bus
            .call_method(
                Some(name.as_str()),
                MPRIS_PATH,
                Some(MPRIS_PLAYER_IFACE),
                "Play",
                &(),
            )
            .await
        {
            debug!("could not resume {name}: {e}");
        }
    }
}

#[derive(Default)]
struct MuterState {
    active: HashMap<(EndpointId, String), CallPhase>,
    backend: Option<Backend>,
    muted_by_us: bool,
    paused_players: Vec<String>,
    safety_timer: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub struct CallMuter {
    bus: Option<Connection>,
    state: Mutex<MuterState>,
}

impl CallMuter {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_bus(bus: Connection) -> Self {
        Self {
            bus: Some(bus),
            state: Mutex::default(),
        }
    }

    pub async fn on_call(self: &Arc<Self>, peer: EndpointId, id: String, phase: CallPhase) {
        match phase {
            CallPhase::Ringing | CallPhase::Talking => {
                let mut state = self.state.lock().await;
                state.active.insert((peer, id), phase);
                if state.active.len() == 1
                    && !state.muted_by_us
                    && state.paused_players.is_empty()
                    && is_mute_on_call_enabled()
                {
                    match tokio::task::spawn_blocking(|| {
                        let Some((backend, already_muted)) = query_muted() else {
                            return Err("neither wpctl nor pactl could query the default sink");
                        };
                        if already_muted {
                            return Ok(None);
                        }
                        set_muted(backend, true);
                        Ok(Some(backend))
                    })
                    .await
                    {
                        Ok(Ok(Some(backend))) => {
                            state.backend = Some(backend);
                            state.muted_by_us = true;
                            info!(?backend, "muted audio for call");
                        }
                        Ok(Ok(None)) => {}
                        Ok(Err(msg)) => warn!("{msg}"),
                        Err(e) => warn!("could not check audio mute state: {e}"),
                    }
                    if let Some(bus) = &self.bus {
                        let paused = pause_playing_media(bus).await;
                        if !paused.is_empty() {
                            info!(count = paused.len(), "paused media for call");
                            state.paused_players = paused;
                        }
                    }
                }
                Self::reset_timer(self, &mut state);
            }
            CallPhase::Ended => {
                let mut state = self.state.lock().await;
                state.active.remove(&(peer, id));
                if state.active.is_empty() {
                    Self::restore_locked(self.bus.as_ref(), &mut state).await;
                } else {
                    Self::reset_timer(self, &mut state);
                }
            }
        }
    }

    fn reset_timer(self: &Arc<Self>, state: &mut MuterState) {
        if let Some(timer) = state.safety_timer.take() {
            timer.abort();
        }
        let timeout = safety_timeout(&state.active);
        let this = self.clone();
        state.safety_timer = Some(tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            this.restore().await;
        }));
    }

    pub async fn restore(&self) {
        let mut state = self.state.lock().await;
        Self::restore_locked(self.bus.as_ref(), &mut state).await;
    }

    async fn restore_locked(bus: Option<&Connection>, state: &mut MuterState) {
        state.active.clear();
        if let Some(timer) = state.safety_timer.take() {
            timer.abort();
        }
        let paused = std::mem::take(&mut state.paused_players);
        if !paused.is_empty()
            && let Some(bus) = bus
        {
            // Match GSConnect: resume players before restoring audio output.
            resume_media(bus, paused).await;
        }
        if state.muted_by_us {
            let backend = state.backend.take();
            state.muted_by_us = false;
            if let Some(backend) = backend {
                let _ = tokio::task::spawn_blocking(move || set_muted(backend, false)).await;
                info!("restored audio after call");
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

    fn test_peer(hex: &str) -> EndpointId {
        hex.parse().unwrap()
    }

    const TEST_PEER_A: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    const TEST_PEER_B: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";

    #[test]
    fn picks_safety_timeout_by_call_phase() {
        let peer = test_peer(TEST_PEER_A);
        let mut active = HashMap::new();
        active.insert((peer, "c1".into()), CallPhase::Ringing);
        assert_eq!(safety_timeout(&active), RINGING_SAFETY_TIMEOUT);
        active.insert((peer, "c1".into()), CallPhase::Talking);
        assert_eq!(safety_timeout(&active), TALKING_SAFETY_TIMEOUT);
        active.insert((peer, "c2".into()), CallPhase::Ringing);
        assert_eq!(safety_timeout(&active), TALKING_SAFETY_TIMEOUT);
        active.remove(&(peer, "c1".into()));
        assert_eq!(safety_timeout(&active), RINGING_SAFETY_TIMEOUT);
    }

    #[tokio::test]
    async fn tracks_ringing_talking_and_outgoing_calls() {
        let peer = test_peer(TEST_PEER_B);
        let muter = Arc::new(CallMuter::new());

        muter.on_call(peer, "in-1".into(), CallPhase::Ringing).await;
        assert_eq!(
            muter.state.lock().await.active.get(&(peer, "in-1".into())),
            Some(&CallPhase::Ringing)
        );
        muter.on_call(peer, "in-1".into(), CallPhase::Talking).await;
        assert_eq!(
            muter.state.lock().await.active.get(&(peer, "in-1".into())),
            Some(&CallPhase::Talking)
        );
        muter.on_call(peer, "in-1".into(), CallPhase::Ended).await;
        assert!(muter.state.lock().await.active.is_empty());

        muter
            .on_call(peer, "out-1".into(), CallPhase::Talking)
            .await;
        assert_eq!(
            muter.state.lock().await.active.get(&(peer, "out-1".into())),
            Some(&CallPhase::Talking)
        );
        muter.on_call(peer, "out-1".into(), CallPhase::Ended).await;
        assert!(muter.state.lock().await.active.is_empty());
        muter.restore().await;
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
