//! Sends files between devices that were paired once.
//!
//! Two paired devices keep each other's public key. To send, the engine finds
//! a live connection to the peer, or dials it, or pushes a wake-up so that the
//! peer dials back; whichever happens first wins. A transfer keeps its id
//! across attempts, so an interrupted one continues where it stopped, and one
//! for an unreachable device waits in a queue that survives restarts.
//!
//! Devices paired with one another form a mesh: each vouches for the ones it
//! paired with, so a new device is known to all after scanning one code.

mod battery;
mod continuity;
mod data;
mod engine;
mod files;
mod media;
mod mesh;
mod once;
mod pairing;
mod proto;
mod relay;
mod ringing;
mod store;
mod transfer;
mod wake;

use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

use tokio::sync::mpsc;

pub use continuity::{
    MAX_CLIPBOARD_IMAGE, Refused, decode_wake_payload, dispatch_inline, read_clipboard_image,
    wake_sender,
};
pub use data::{DataBody, ReceivedData};
pub use engine::{Engine, needs_sync, queued_for_anyone, wake_is_ready_notice};
pub use files::{Source, spool};
pub use iroh::{EndpointId, RelayUrl};
pub use proto::{
    Battery, CallAlert, CallPhase, Clipboard, DeviceKind, Features, Media, MediaAction,
    MediaControl, NotificationAction, NotificationButton, RemoteNotification, RingRequest,
    WakePayload, content,
};
pub use store::NotificationApps;

pub struct Config {
    /// Private to this user: holds the device key.
    pub data_dir: PathBuf,
    pub download_dir: PathBuf,
    /// Used until the user picks a name.
    pub default_name: String,
    pub kind: DeviceKind,
    /// What this client can make use of, by the names in [`content`] or its
    /// own. The others hear this first, so it has to be right from the start.
    pub receives: Vec<String>,
    /// Stays the same when this client is installed again on the same device,
    /// so that it can find the entry it left behind. Paired devices receive
    /// it, so pass a one-way hash and never an identifier of the platform.
    pub mark: Option<String>,
    pub network: Network,
    /// Desktop daemons advertise on the LAN and expire idle desktop links.
    /// Mobile clients manage connections through `watch_peers` and may park.
    pub resident: bool,
}

pub enum Network {
    /// Find peers anywhere, through the public iroh relays or your own.
    Internet { relays: Vec<RelayUrl> },
    /// Direct addresses only.
    Local,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    pub id: EndpointId,
    pub name: String,
    pub kind: DeviceKind,
    pub connected: bool,
    /// Carries our own [`Config::mark`]: what an earlier installation on this
    /// very device left behind.
    pub same_hardware: bool,
    /// Last direct observation, in Unix milliseconds. Until this client has
    /// one of its own, that of the device that introduced the two.
    pub last_seen_ms: Option<u64>,
    /// Empty until direct contact, or when both versions match.
    pub version_note: String,
    /// What the user lets us send it.
    pub share: Features,
    /// What it takes right now, by the names in [`content`] or its own.
    pub receives: BTreeSet<String>,
    /// Only while connected, and only if it has one.
    pub battery: Option<Battery>,
    /// What plays there, as of now. Only while connected.
    pub media: Option<Media>,
    /// Set while it rings because we asked it to, and shortly after.
    pub ring: Option<RingStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingStatus {
    /// Asked to ring and not known to have stopped, so offer to stop it.
    pub on: bool,
    /// The last thing we asked for did not work.
    pub failed: bool,
    /// How it goes, for the user.
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    /// The other device cannot be reached right now. Continues by itself.
    Waiting,
    Active,
    Done,
    Failed,
    Cancelled,
}

impl Phase {
    pub fn is_final(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone)]
pub struct Transfer {
    pub id: String,
    pub peer: EndpointId,
    pub peer_name: String,
    pub direction: Direction,
    pub phase: Phase,
    /// Top-level names: one entry per file or folder the user picked.
    pub names: Vec<String>,
    pub file_count: usize,
    pub text: Option<String>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub bytes_per_second: Option<u64>,
    pub seconds_remaining: Option<u64>,
    /// Bytes are flowing device to device rather than through a relay.
    pub direct: bool,
    /// Where received files ended up.
    pub saved: Vec<PathBuf>,
    pub error: Option<String>,
}

impl Transfer {
    /// The web address a paired device shared, for desktops to open when it
    /// arrives. Only for text that is nothing but a link, and never from a
    /// guest: a one-time code does not let anyone open pages here.
    pub fn link(&self) -> Option<String> {
        if self.direction != Direction::Receive
            || self.phase != Phase::Done
            || self.id.starts_with(once::GUEST_ID)
        {
            return None;
        }
        let text = self.text.as_deref()?.trim();
        // The parser would silently drop line breaks inside the text.
        if text.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return None;
        }
        let url = reqwest::Url::parse(text).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| url.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardEvent {
    /// Where the text was copied.
    pub peer: EndpointId,
    pub peer_name: String,
    pub item: Clipboard,
    /// Reconnecting peers can offer text older than a local copy.
    pub from_greeting: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImageEvent {
    pub peer: EndpointId,
    pub peer_name: String,
    /// Stays until something else arrives for the clipboard.
    pub path: PathBuf,
    /// "image/png" or "image/jpeg".
    pub mime: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationEvent {
    pub peer: EndpointId,
    pub peer_name: String,
    pub notification: RemoteNotification,
}

/// `peer` pressed a button of one of our notifications.
#[derive(Debug, Clone)]
pub struct ActionEvent {
    pub peer: EndpointId,
    pub action: NotificationAction,
    pub(crate) done: mpsc::Sender<Result<(), String>>,
}

impl ActionEvent {
    /// Tells `peer` what came of it. A reason is shown to the user there.
    /// Dropping the event without an answer also refuses.
    pub fn finish(&self, result: Result<(), String>) {
        let _ = self.done.try_send(result);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEvent {
    pub peer: EndpointId,
    pub peer_name: String,
    pub call: CallAlert,
}

/// `peer` wants this device to ring, or to stop. Answer with
/// [`Engine::report_ring`] and the same id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingEvent {
    pub peer: EndpointId,
    pub peer_name: String,
    pub id: String,
    pub on: bool,
}

#[derive(Debug, Clone)]
pub enum Event {
    PeersChanged,
    /// Paired by hand. A device that the mesh introduced only shows up in
    /// [`Event::PeersChanged`].
    Paired(Peer),
    /// The device key for wake-ups was replaced; register for push again.
    WakeKeyChanged,
    /// A connection problem reported by the relay.
    RelayWarning(String),
    Transfer(Arc<Transfer>),
    Clipboard(ClipboardEvent),
    ClipboardImage(ClipboardImageEvent),
    Notification(NotificationEvent),
    /// One of our notifications was dismissed on `peer`.
    NotificationDismissed {
        peer: EndpointId,
        id: String,
    },
    NotificationAction(ActionEvent),
    Call(CallEvent),
    Ring(RingEvent),
    /// A device that sees our [`Engine::set_media`] pressed a button of it.
    MediaControl {
        peer: EndpointId,
        control: MediaControl,
    },
    FeaturesChanged(Features),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_from_paired_devices_open() {
        let received = |id: &str, text: &str| Transfer {
            id: id.into(),
            peer: iroh::SecretKey::from_bytes(&[7; 32]).public(),
            peer_name: "Phone".into(),
            direction: Direction::Receive,
            phase: Phase::Done,
            names: Vec::new(),
            file_count: 0,
            text: Some(text.into()),
            bytes_done: 0,
            bytes_per_second: None,
            seconds_remaining: None,
            bytes_total: 0,
            direct: true,
            saved: Vec::new(),
            error: None,
        };
        let link = |text| received("a1", text).link();
        assert_eq!(
            link(" HTTPS://Example.com/a?b=c#d\n").as_deref(),
            Some("https://example.com/a?b=c#d")
        );
        assert_eq!(
            link("http://192.168.1.5:8080/\"x\"").as_deref(),
            Some("http://192.168.1.5:8080/%22x%22")
        );
        for text in [
            "",
            "example.com",
            "Look: https://example.com",
            "https://example.com\nhttps://example.org",
            "https://",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ms-settings:privacy",
            "selo://pair/abc",
            "--help",
        ] {
            assert_eq!(link(text), None, "{text}");
        }

        let url = "https://example.com";
        assert_eq!(received("once-a1", url).link(), None, "guest");
        let mut t = received("a1", url);
        t.phase = Phase::Active;
        assert_eq!(t.link(), None, "not finished");
        t.phase = Phase::Done;
        t.direction = Direction::Send;
        assert_eq!(t.link(), None, "ours");
    }
}
