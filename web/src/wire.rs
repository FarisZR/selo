//! Wire format for the file subset of the native one-time protocol.

use anyhow::{Context, Result, bail};
use data_encoding::BASE64URL_NOPAD;
use iroh::{
    EndpointAddr,
    endpoint::{RecvStream, SendStream, VarInt},
};
use serde::{Deserialize, Serialize};

pub const ALPN_ONCE: &[u8] = b"selo-once/1";

// Version, endpoint address and secret in native Selo's postcard field order.
pub fn receive_link(addr: &EndpointAddr, secret: &[u8; 16]) -> Result<String> {
    let bytes = postcard::to_allocvec(&(1u8, addr, secret))?;
    Ok(format!("selo://receive/{}", BASE64URL_NOPAD.encode(&bytes)))
}

/// Stream reset code: the user cancelled, as opposed to the link failing.
pub const RESET_CANCELLED: VarInt = VarInt::from_u32(1);

const MAX_MESSAGE: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferFile {
    /// Relative path with `/` separators.
    pub path: String,
    pub size: u64,
    /// Seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    /// Stable across retries, which is what makes resuming safe: the same id
    /// always means the same files.
    pub id: String,
    #[serde(default)]
    pub files: Vec<OfferFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Msg {
    Ack,
    Offer(Offer),
    Accept { offsets: Vec<u64> },
    Reject { reason: String },
    Done,
}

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
