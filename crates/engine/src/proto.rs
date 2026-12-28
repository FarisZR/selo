//! Wire messages. Every exchange is one bidirectional QUIC stream that starts
//! with a length-prefixed JSON message; file bytes follow raw. QUIC already
//! encrypts and authenticates, so there is no second layer of hashing.

use anyhow::{Context, Result, bail};
use iroh::{
    EndpointAddr, EndpointId,
    endpoint::{
        ConnectError, ConnectingError, ConnectionError, RecvStream, SendStream, TransportErrorCode,
        VarInt,
    },
};
use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Phone,
    Tablet,
    Laptop,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clipboard {
    pub id: String,
    pub text: String,
    pub timestamp_ms: u64,
    /// Where it was copied, which may not be who passed it on.
    pub origin: EndpointId,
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
}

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
        reason: String,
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
    Notification(RemoteNotification),
    NotificationDismiss {
        id: String,
    },
    Call(CallAlert),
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
}

impl WakePayload {
    /// While a phone is offline, a push replaces an earlier one with the same
    /// topic. A copied text must not replace the news of a waiting file.
    pub fn topic(&self) -> &'static str {
        match self {
            Self::Clipboard { .. } => "selo-clip",
            Self::Notification { .. } => "selo-note",
            Self::NotificationDismiss { .. } => "selo-dismiss",
            Self::Call { .. } => TOPIC_CALL,
        }
    }
}

pub const TOPIC_WAKE: &str = "selo";
pub const TOPIC_CALL: &str = "selo-call";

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
    serde_json::from_slice(&body).context("unreadable message")
}
