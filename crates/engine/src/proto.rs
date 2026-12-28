//! Wire messages. Every exchange is one bidirectional QUIC stream that starts
//! with a length-prefixed JSON message; the bytes of files and images follow
//! raw. QUIC already encrypts and authenticates, so there is no second layer
//! of hashing.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use bytes::Bytes;
use iroh::{
    EndpointAddr, EndpointId,
    endpoint::{
        ConnectError, ConnectingError, ConnectionError, RecvStream, SendStream, TransportErrorCode,
        VarInt,
    },
};
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::mesh::MeshSync;

/// One transfer authorised by a temporary receive code.
pub const ALPN_ONCE: &[u8] = b"selo-once/1";
/// Transfers between devices that are already paired.
pub const ALPN_LINK: &[u8] = b"selo-link/1";
/// First contact, authorised by the secret in the pairing link.
pub const ALPN_PAIR: &[u8] = b"selo-pair/1";
/// First contact between two devices that a third one paired with.
pub const ALPN_INTRO: &[u8] = b"selo-intro/1";

pub const UPDATE_BOTH: &str =
    "These versions of Selo can’t connect. Update both devices and try again.";

/// Only the explicit TLS no_application_protocol alert indicates a mismatch.
/// Losing connectivity or failing authentication is not an update signal.
pub fn incompatible(error: &ConnectError) -> bool {
    closed_with(error, TransportErrorCode::crypto(120))
}

/// The host validates one route, but the answer can reach it over another
/// one first. That says nothing about the peer: dial again.
pub fn route_changed(error: &ConnectError) -> bool {
    closed_with(error, TransportErrorCode::INVALID_TOKEN)
}

fn closed_with(error: &ConnectError, code: TransportErrorCode) -> bool {
    let source = match error {
        ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        }
        | ConnectError::Connection { source, .. } => source,
        _ => return false,
    };
    matches!(source, ConnectionError::ConnectionClosed(close)
        if close.error_code == code)
}

/// Connection close codes.
pub const CLOSE_NORMAL: VarInt = VarInt::from_u32(0);
pub const CLOSE_NOT_PAIRED: VarInt = VarInt::from_u32(1);
/// Stream reset code: the user cancelled, as opposed to the link failing.
pub const RESET_CANCELLED: VarInt = VarInt::from_u32(1);

const MAX_MESSAGE: usize = 8 * 1024 * 1024;

/// The answer to content that is turned off, or newer than this version.
pub const NOT_TAKEN: &str = "The other device doesn’t accept this. It may need a newer Selo.";

/// The `code` of a refusal, for programs. The `reason` is for people.
pub const CODE_NOT_TAKEN: &str = "not_taken";

/// Names for what one device can send another. See docs/extending.md before
/// adding one.
pub mod content {
    use std::collections::{BTreeMap, BTreeSet};

    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::{Map, Value};

    pub const FILE: &str = "file";
    pub const TEXT: &str = "text";
    pub const CLIPBOARD: &str = "clipboard";
    /// Under the same switch as copied text, but only for clients that turn
    /// it on: they need a clipboard that takes images.
    pub const CLIPBOARD_IMAGE: &str = "clipboard_image";
    pub const NOTIFICATION: &str = "notification";
    pub const CALL: &str = "call";
    pub const BATTERY: &str = "battery";
    /// Presses of a button on one of this device's own notifications. Only a
    /// device that can carry them out lists it.
    pub const NOTIFICATION_ACTION: &str = "notification_action";
    /// Rings loudly when asked, so that someone can find the device.
    pub const RING: &str = "ring";
    /// What a device takes that sends no list. Those versions are out there,
    /// so this never changes.
    pub const BASIC: [&str; 5] = [FILE, TEXT, CLIPBOARD, NOTIFICATION, CALL];
    /// Something newer than this version. Nobody takes it.
    pub(crate) const UNKNOWN: &str = "";

    const MAX_NAMES: usize = 64;

    /// Ours are plain words. Another client puts a domain in front of its own,
    /// like `org.example.todo`, so that no two mean different things.
    pub(crate) fn is_name(name: &str) -> bool {
        let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b);
        (1..=64).contains(&name.len()) && name.bytes().all(allowed)
    }

    /// Each name comes with an object, still empty, so that a later version
    /// can say more about one, such as the largest image it takes.
    pub(crate) fn serialize<S: Serializer>(
        names: &Option<BTreeSet<String>>,
        to: S,
    ) -> Result<S::Ok, S::Error> {
        let details = |name| (name, Map::new());
        let names = names.iter().flatten().map(details);
        names.collect::<BTreeMap<_, _>>().serialize(to)
    }

    /// Skips what it cannot read. Failing here would refuse the whole device.
    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        from: D,
    ) -> Result<Option<BTreeSet<String>>, D::Error> {
        let Value::Object(names) = Value::deserialize(from)? else {
            return Ok(None);
        };
        let names = names.into_iter().filter(|(_, v)| v.is_object());
        let names = names.map(|(name, _)| name).filter(|name| is_name(name));
        let mut names: Vec<_> = names.collect();
        // Ours first, so that a long list of others cannot push them out.
        names.sort_by_key(|name| name.contains('.'));
        names.truncate(MAX_NAMES);
        Ok(Some(names.into_iter().collect()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Phone,
    Tablet,
    Laptop,
    /// Also a kind that this version does not know yet.
    #[serde(other)]
    Desktop,
}

impl DeviceKind {
    pub(crate) fn mobile(self) -> bool {
        matches!(self, Self::Phone | Self::Tablet)
    }
}

/// Where to push a wake-up so a sleeping phone starts listening. It is a
/// Web Push subscription plus the key that signs for it, so holding one is
/// what allows a device to wake its owner. Only paired devices receive it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeTarget {
    pub url: String,
    pub p256dh: String,
    pub auth: String,
    pub vapid_pkcs8: String,
}

impl std::fmt::Debug for WakeTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WakeTarget(..)")
    }
}

/// What a device tells its peers about itself, on every connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub name: String,
    pub kind: DeviceKind,
    /// Informational only. The negotiated protocol decides compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// This device never forwards a received clipboard in a greeting.
    #[serde(default)]
    pub private_clipboard: bool,
    pub addr: EndpointAddr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<WakeTarget>,
    /// What continuity events this device wants to receive.
    /// Absent from older devices, which means everything is accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepts: Option<Features>,
    /// Everything this device takes, by the names in [`content`] and any that
    /// only its client knows. Devices without it go by `accepts`.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "content")]
    pub receives: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferFile {
    /// Relative path with `/` separators.
    pub path: String,
    pub size: u64,
    /// Seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offer {
    /// Stable across retries, which is what makes resuming safe: the same id
    /// always means the same files.
    pub id: String,
    #[serde(default)]
    pub files: Vec<OfferFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl Offer {
    pub fn content(&self) -> &'static str {
        match (self.files.is_empty(), &self.text) {
            (false, None) => content::FILE,
            (true, Some(_)) => content::TEXT,
            // Nobody sends both, and one could hide behind the other.
            _ => content::UNKNOWN,
        }
    }
}

/// What this device shares with the others, and shows from them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Features {
    #[serde(default = "default_true")]
    pub clipboard: bool,
    #[serde(default = "default_true")]
    pub notifications: bool,
    #[serde(default = "default_true")]
    pub calls: bool,
}

fn default_true() -> bool {
    true
}

impl Default for Features {
    fn default() -> Self {
        Self::of(|_| true)
    }
}

impl Features {
    pub(crate) fn of(allowed: impl Fn(&str) -> bool) -> Self {
        Self {
            clipboard: allowed(content::CLIPBOARD),
            notifications: allowed(content::NOTIFICATION),
            calls: allowed(content::CALL),
        }
    }

    /// Whether the user's switches let `content` through.
    pub(crate) fn allow(self, content: &str) -> bool {
        match content {
            content::FILE | content::TEXT => true,
            content::CLIPBOARD | content::CLIPBOARD_IMAGE => self.clipboard,
            content::NOTIFICATION | content::NOTIFICATION_ACTION => self.notifications,
            content::CALL => self.calls,
            // Without a switch. It says little, and only to one's own devices.
            content::BATTERY => true,
            // Only phones can, and those have a switch of their own.
            content::RING => true,
            // Another client's own. A name of ours needs a line above: without
            // one it is not sent, rather than sent despite a switch.
            other => other.contains('.'),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clipboard {
    pub id: String,
    pub text: String,
    pub timestamp_ms: u64,
    /// Where it was copied, which may not be who passed it on.
    pub origin: EndpointId,
}

/// Announces a copied image. The bytes follow once the peer has accepted it,
/// so one that does not want it is not sent megabytes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardImage {
    pub mime: String,
    pub size: u64,
    pub timestamp_ms: u64,
    #[serde(skip)]
    pub bytes: Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteNotification {
    pub id: String,
    /// The display key stays the same when a phone replaces a notification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismiss_id: Option<String>,
    /// A stable identifier even when two apps have the same display name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_id: String,
    pub app: String,
    pub title: String,
    pub text: String,
    pub timestamp_ms: u64,
    /// An extra: a device that does not know them still shows the message.
    /// The ones that matter most come first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<NotificationButton>,
}

/// A button that a notification has on the device it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationButton {
    pub id: String,
    pub title: String,
    /// It takes a text to send.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reply: bool,
}

/// Presses a button of a notification on the device it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationAction {
    /// Stays the same when trying again, so that a reply is sent only once.
    pub id: String,
    /// The `dismiss_id` of the notification, which names one exact message.
    pub notification: String,
    pub button: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl NotificationAction {
    pub fn new(
        notification: &RemoteNotification,
        button: &NotificationButton,
        text: Option<String>,
    ) -> Self {
        let shown = notification.dismiss_id.as_ref();
        Self {
            id: crate::engine::new_id(),
            notification: shown.unwrap_or(&notification.id).clone(),
            button: button.id.clone(),
            text,
        }
    }
}

pub const MAX_BUTTONS: usize = 5;

impl RemoteNotification {
    pub fn clamped(mut self) -> Self {
        // Earlier phones sent the Android notification key but no package.
        if self.app_id.is_empty() {
            self.app_id = self
                .id
                .split('|')
                .nth(1)
                .filter(|p| !p.is_empty())
                .unwrap_or(&self.app)
                .to_owned();
        }
        self.app_id.retain(|c| !c.is_control());
        clamp(&mut self.app_id, 255);
        clamp(&mut self.app, 80);
        clamp(&mut self.title, 200);
        clamp(&mut self.text, 1000);
        self.buttons.truncate(MAX_BUTTONS);
        for button in &mut self.buttons {
            clamp(&mut button.title, 40);
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallPhase {
    Ringing,
    Talking,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallAlert {
    pub id: String,
    pub caller: String,
    pub app: String,
    pub phase: CallPhase,
    pub timestamp_ms: u64,
}

impl CallAlert {
    pub fn clamped(mut self) -> Self {
        clamp(&mut self.caller, 200);
        clamp(&mut self.app, 80);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Battery {
    pub percent: u8,
    /// False on a charger that is no longer charging, as when it is full.
    pub charging: bool,
}

pub fn clamp(text: &mut String, max_chars: usize) {
    if let Some((end, _)) = text.char_indices().nth(max_chars) {
        text.truncate(end);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Msg {
    Hello {
        device: DeviceInfo,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mesh: Option<MeshSync>,
        /// For a device that was away when it was copied.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clipboard: Option<Clipboard>,
    },
    Offer(Offer),
    /// How many bytes of each file the receiver already has.
    Accept {
        offsets: Vec<u64>,
    },
    Reject {
        /// For the user.
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    /// Everything is on the receiver's disk under its final name.
    Done,
    Pair {
        secret: String,
        device: DeviceInfo,
        /// Set if the joining device already shares a mesh with others.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mesh_id: Option<String>,
    },
    Paired {
        device: DeviceInfo,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mesh: Option<MeshSync>,
    },
    Unpair,
    MeshSync(MeshSync),
    Introduce {
        device: DeviceInfo,
        mesh: MeshSync,
    },
    Ack,
    Clipboard(Clipboard),
    ClipboardImage(ClipboardImage),
    Notification(RemoteNotification),
    NotificationDismiss {
        id: String,
    },
    NotificationAction(NotificationAction),
    Call(CallAlert),
    Battery(Battery),
    /// Asks a device to ring, or to stop ringing.
    Ring {
        id: String,
        on: bool,
        timestamp_ms: u64,
    },
    /// The answer, sent when that starts and ends. Any device can ask, so
    /// this is not content that it has to list.
    Ringing {
        id: String,
        on: bool,
        /// Why it cannot ring, for the user.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        problem: Option<String>,
    },
    /// From a newer version, which should hear that we do not take it.
    #[serde(other)]
    Unknown,
}

impl Msg {
    pub fn reject(reason: impl Into<String>) -> Self {
        let (reason, code) = (reason.into(), None);
        Self::Reject { reason, code }
    }

    /// What this delivers to the user, unless it only concerns the engines.
    pub fn content(&self) -> Option<&'static str> {
        match self {
            Self::Offer(offer) => Some(offer.content()),
            Self::Clipboard(_) => Some(content::CLIPBOARD),
            Self::ClipboardImage(_) => Some(content::CLIPBOARD_IMAGE),
            Self::Notification(_) => Some(content::NOTIFICATION),
            Self::NotificationAction(_) => Some(content::NOTIFICATION_ACTION),
            Self::Call(_) => Some(content::CALL),
            Self::Battery(_) => Some(content::BATTERY),
            Self::Ring { .. } => Some(content::RING),
            Self::Unknown => Some(content::UNKNOWN),
            _ => None,
        }
    }
}

/// Body of a wake-up push.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wake {
    pub from: EndpointAddr,
    /// `false`: I have something for you. `true`: I am reachable again, so
    /// send me anything you were holding.
    #[serde(default)]
    pub ready: bool,
    /// Small enough to deliver right here, without starting an engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<WakePayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WakePayload {
    Clipboard {
        from_name: String,
        item: Clipboard,
    },
    Notification {
        from_name: String,
        notification: RemoteNotification,
    },
    NotificationDismiss {
        id: String,
    },
    Call {
        from_name: String,
        call: CallAlert,
    },
    Ring {
        from_name: String,
        id: String,
        on: bool,
        timestamp_ms: u64,
    },
    /// From a newer version. A push has no reply, so it is only ignored.
    #[serde(other)]
    Unknown,
}

impl WakePayload {
    pub fn content(&self) -> Option<&'static str> {
        match self {
            Self::Clipboard { .. } => Some(content::CLIPBOARD),
            Self::Notification { .. } => Some(content::NOTIFICATION),
            Self::NotificationDismiss { .. } => None,
            Self::Call { .. } => Some(content::CALL),
            Self::Ring { .. } => Some(content::RING),
            Self::Unknown => Some(content::UNKNOWN),
        }
    }

    /// While a phone is offline, a push replaces an earlier one with the same
    /// topic. A copied text must not replace the news of a waiting file.
    pub fn topic(&self) -> &'static str {
        match self {
            Self::Clipboard { .. } => "selo-clip",
            Self::Notification { .. } => "selo-note",
            Self::NotificationDismiss { .. } => "selo-dismiss",
            Self::Call { .. } => TOPIC_CALL,
            Self::Ring { on: true, .. } => TOPIC_RING,
            Self::Ring { on: false, .. } => TOPIC_RING_STOP,
            Self::Unknown => TOPIC_WAKE,
        }
    }
}

pub const TOPIC_WAKE: &str = "selo";
pub const TOPIC_CALL: &str = "selo-call";
pub const TOPIC_RING: &str = "selo-ring";
pub const TOPIC_RING_STOP: &str = "selo-ring-stop";

pub async fn write_msg(send: &mut SendStream, msg: &Msg) -> Result<()> {
    let body = serde_json::to_vec(msg)?;
    if body.len() > MAX_MESSAGE {
        bail!("too many files for one transfer");
    }
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    send.write_all(&frame).await?;
    Ok(())
}

pub async fn read_msg(recv: &mut RecvStream) -> Result<Msg> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_MESSAGE {
        bail!("message too large");
    }
    let mut body = vec![0u8; len];
    recv.read_exact(&mut body).await?;
    // Something in it is newer than this version, so it gets the same answer
    // as an unknown message. The error itself could quote private text.
    Ok(serde_json::from_slice(&body).unwrap_or_else(|e| {
        debug!(column = e.column(), "unreadable message");
        Msg::Unknown
    }))
}
