//! Wire messages. Every exchange is one bidirectional QUIC stream that starts
//! with a length-prefixed JSON message; a data header is followed by raw bytes. QUIC already encrypts and authenticates, so there is no second layer
//! of hashing.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use data_encoding::BASE64;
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
pub const ALPN_LINK: &[u8] = b"selo-link/2";
/// First contact, authorised by the secret in the pairing link.
pub const ALPN_PAIR: &[u8] = b"selo-pair/2";
/// First contact between two devices that a third one paired with.
pub const ALPN_INTRO: &[u8] = b"selo-intro/2";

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
pub const CODE_BUSY: &str = "busy";
pub const CODE_NOT_TAKEN: &str = "not_taken";

/// Names for what one device can send another. See docs/extending.md before
/// adding one.
pub mod content {
    use std::collections::BTreeSet;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::Value;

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
    pub const NOTIFICATION_DISMISS: &str = "notification_dismiss";
    pub const RINGING: &str = "ringing";
    /// Something newer than this version. Nobody takes it.
    pub(crate) const UNKNOWN: &str = "";

    pub(crate) const MAX_NAMES: usize = 64;

    pub fn is_name(name: &str) -> bool {
        let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b);
        (1..=64).contains(&name.len())
            && name.bytes().all(allowed)
            && name.split('.').all(|label| !label.is_empty())
    }

    /// Each name comes with an object, still empty, so that a later version
    /// can say more about one, such as the largest image it takes.
    pub(crate) fn serialize<S: Serializer>(
        names: &Option<BTreeSet<String>>,
        to: S,
    ) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Details {}
        to.collect_map(names.iter().flatten().map(|name| (name, Details {})))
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
        Ok(Some(names.take(MAX_NAMES).collect()))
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
    /// Can the platform handle small messages without starting the engine?
    #[serde(default)]
    pub inline: bool,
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
    pub addr: EndpointAddr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<WakeTarget>,
    /// An absent or unreadable list advertises nothing.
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
    /// An eager paired body is already in flight. Guests always wait for offsets.
    #[serde(skip)]
    pub eager: bool,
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
        Self {
            clipboard: true,
            notifications: true,
            calls: true,
        }
    }
}

impl Features {
    /// Whether the user's switches let `content` through.
    pub(crate) fn allow(self, content: &str) -> bool {
        match content {
            content::CLIPBOARD | content::CLIPBOARD_IMAGE => self.clipboard,
            content::NOTIFICATION | content::NOTIFICATION_ACTION => self.notifications,
            content::CALL => self.calls,
            // Ungrouped capabilities follow the client's explicit list.
            _ => true,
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

/// A short body can travel with its header. A sender can also request
/// offsets for a short body, e.g. when reading from an existing file.
pub(crate) const EAGER_LIMIT: u64 = 256 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Data {
    pub capability: String,
    pub id: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub metadata: serde_json::Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resume: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replay: bool,
    /// Only in memory. On a paired link the bytes follow the JSON header.
    #[serde(skip)]
    pub body: Vec<u8>,
}

impl std::fmt::Debug for Data {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Data")
            .field("capability", &self.capability)
            .field("id", &self.id)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl Data {
    pub fn new(capability: &str, id: String, body: Vec<u8>) -> Self {
        Self {
            capability: capability.into(),
            id,
            size: body.len() as u64,
            metadata: serde_json::Value::Null,
            resume: false,
            queued: false,
            replay: false,
            body,
        }
    }

    pub fn stream(capability: &str, id: String, size: u64) -> Self {
        Self {
            size,
            resume: true,
            ..Self::new(capability, id, vec![])
        }
    }

    pub fn waits_for_accept(&self) -> bool {
        self.resume || self.size > EAGER_LIMIT
    }

    pub fn json(capability: &str, value: &impl Serialize) -> Self {
        Self::json_with_id(capability, crate::engine::new_id(), value)
    }

    pub fn json_with_id(capability: &str, id: String, value: &impl Serialize) -> Self {
        Self::new(
            capability,
            id,
            serde_json::to_vec(value).expect("serializable capability payload"),
        )
    }

    pub fn valid(&self) -> bool {
        content::is_name(&self.capability)
            && (1..=64).contains(&self.id.len())
            && self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RingRequest {
    pub id: String,
    pub on: bool,
    pub timestamp_ms: u64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RingReport {
    pub id: String,
    pub on: bool,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Msg {
    Hello {
        device: DeviceInfo,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mesh: Option<MeshSync>,
    },
    /// Only the one-time transfer protocol uses the old offer.
    Offer(Offer),
    Data(Data),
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
    /// From a newer version, which should hear that we do not take it.
    #[serde(other)]
    Unknown,
}

impl Msg {
    pub fn not_taken() -> Self {
        Self::Reject {
            reason: NOT_TAKEN.into(),
            code: Some(CODE_NOT_TAKEN.into()),
        }
    }

    pub fn reject(reason: impl Into<String>) -> Self {
        let (reason, code) = (reason.into(), None);
        Self::Reject { reason, code }
    }

    pub fn data(capability: &str, value: &impl Serialize) -> Self {
        Self::Data(Data::json(capability, value))
    }

    pub fn content(&self) -> Option<&str> {
        match self {
            Self::Offer(offer) => Some(offer.content()),
            Self::Data(data) => Some(&data.capability),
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
#[serde(from = "InlineData", into = "InlineData")]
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
    Unknown,
}

/// Push services need a self-contained JSON document.
#[derive(Serialize, Deserialize)]
struct InlineData {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    from_name: String,
    capability: String,
    id: String,
    payload: String,
}

impl From<WakePayload> for InlineData {
    fn from(payload: WakePayload) -> Self {
        use WakePayload::*;
        let (from_name, data) = match payload {
            Clipboard { from_name, item } => (
                from_name,
                Data::json_with_id(content::CLIPBOARD, item.id.clone(), &item),
            ),
            Notification {
                from_name,
                notification,
            } => (from_name, Data::json(content::NOTIFICATION, &notification)),
            NotificationDismiss { id } => (
                String::new(),
                Data::json(content::NOTIFICATION_DISMISS, &id),
            ),
            Call { from_name, call } => (from_name, Data::json(content::CALL, &call)),
            Ring {
                from_name,
                id,
                on,
                timestamp_ms,
            } => (
                from_name,
                Data::json(
                    content::RING,
                    &RingRequest {
                        id,
                        on,
                        timestamp_ms,
                    },
                ),
            ),
            Unknown => (
                String::new(),
                Data::new(content::UNKNOWN, String::new(), vec![]),
            ),
        };
        Self {
            from_name,
            capability: data.capability,
            id: data.id,
            payload: BASE64.encode(&data.body),
        }
    }
}

impl From<InlineData> for WakePayload {
    fn from(
        InlineData {
            from_name,
            capability,
            id,
            payload,
        }: InlineData,
    ) -> Self {
        let data = Data::new(&capability, id, vec![]);
        if !data.valid() {
            return Self::Unknown;
        }
        let Ok(body) = BASE64.decode(payload.as_bytes()) else {
            return Self::Unknown;
        };
        match data.capability.as_str() {
            content::CLIPBOARD => {
                serde_json::from_slice(&body).map(|item| Self::Clipboard { from_name, item })
            }
            content::NOTIFICATION => {
                serde_json::from_slice(&body).map(|notification| Self::Notification {
                    from_name,
                    notification,
                })
            }
            content::NOTIFICATION_DISMISS => {
                serde_json::from_slice(&body).map(|id| Self::NotificationDismiss { id })
            }
            content::CALL => {
                serde_json::from_slice(&body).map(|call| Self::Call { from_name, call })
            }
            content::RING => serde_json::from_slice(&body).map(
                |RingRequest {
                     id,
                     on,
                     timestamp_ms,
                 }| Self::Ring {
                    from_name,
                    id,
                    on,
                    timestamp_ms,
                },
            ),
            _ => return Self::Unknown,
        }
        .unwrap_or(Self::Unknown)
    }
}

impl WakePayload {
    pub fn content(&self) -> Option<&'static str> {
        match self {
            Self::Clipboard { .. } => Some(content::CLIPBOARD),
            Self::Notification { .. } => Some(content::NOTIFICATION),
            Self::NotificationDismiss { .. } => Some(content::NOTIFICATION_DISMISS),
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
    let mut frame = Vec::with_capacity(256);
    frame.extend_from_slice(&[0; 4]);
    serde_json::to_writer(&mut frame, msg)?;
    let len = frame.len() - 4;
    if len > MAX_MESSAGE {
        bail!("too many files for one transfer");
    }
    frame[..4].copy_from_slice(&(len as u32).to_be_bytes());
    if let Msg::Data(data) = msg
        && !data.waits_for_accept()
    {
        frame.extend_from_slice(&data.body);
    }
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
