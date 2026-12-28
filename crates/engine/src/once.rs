//! A separate protocol accepts exactly one offer. It never exchanges device
//! information, adopts a connection, or grants access to continuity events.
use crate::{
    Engine, Source,
    continuity::refuse,
    engine::{Inner, new_id},
    files,
    pairing::PairLink,
    proto::{self, Msg, Offer},
    transfer::reply,
};
use anyhow::{Result, bail, ensure};
use data_encoding::HEXLOWER;
use iroh::{EndpointAddr, EndpointId, endpoint::Connection};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PREFIX: &str = "selo://receive/";
/// Starts the id of every transfer received from a guest. We assign these ids.
pub(crate) const GUEST_ID: &str = "once-";
const LIFETIME: Duration = Duration::from_secs(600);
const DAY: u64 = 24 * 60 * 60;
const INVALID: &str = "This code expired or was already used. Ask for a new code.";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn code_id(secret: &[u8; 16]) -> String {
    format!(
        "{GUEST_ID}{}",
        HEXLOWER.encode(&digest(&SHA256, secret).as_ref()[..16])
    )
}

pub(crate) struct Invitation {
    id: String,
    issued: Instant,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Destination {
    pub addr: EndpointAddr,
    pub secret: [u8; 16],
    until: u64,
}

impl std::fmt::Debug for Destination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Destination")
            .field("peer", &self.addr.id)
            .finish_non_exhaustive()
    }
}

impl Destination {
    pub fn expired(&self) -> bool {
        now() >= self.until
    }
}

/// After the first offer, only the same endpoint retrying the exact same
/// transfer can resume it. Neither the secret nor file contents are saved here.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Claim {
    id: String,
    peer: EndpointId,
    offer: [u8; 32],
    until: u64,
}

impl Engine {
    /// Returns a shareable link and the local id of the incoming transfer.
    pub async fn start_receiving(&self) -> Result<(String, String)> {
        let secret = rand::random();
        let link = PairLink::new(self.inner.addr().await, secret).encode_as(PREFIX)?;
        let id = code_id(&secret);
        *self.inner.invitation.lock().unwrap() = Some(Invitation {
            id: id.clone(),
            issued: Instant::now(),
        });
        Ok((link, id))
    }

    pub fn stop_receiving(&self, id: &str) {
        let mut slot = self.inner.invitation.lock().unwrap();
        if slot.as_ref().is_some_and(|inv| inv.id == id) {
            *slot = None;
        }
    }

    pub fn send_paths_once(&self, code: &str, paths: &[PathBuf]) -> Result<String> {
        self.send_once(code, files::collect(paths)?, None)
    }

    pub fn send_once(
        &self,
        code: &str,
        files: Vec<Source>,
        text: Option<String>,
    ) -> Result<String> {
        ensure!(
            files.is_empty() == text.is_some(),
            "Choose files or enter text"
        );
        if let Some(text) = &text {
            ensure!(
                !text.is_empty() && text.len() <= 4 * 1024 * 1024,
                "Send nonempty text up to 4 MB"
            );
        }
        let link = PairLink::decode_as(code, PREFIX)
            .map_err(|_| anyhow::anyhow!("Enter a one-time transfer link"))?;
        ensure!(link.addr.id != self.id(), "Use a code from another device");
        let dest = Destination {
            addr: link.addr,
            secret: link.secret,
            until: now() + DAY,
        };
        self.inner
            .enqueue(dest.addr.id, new_id(), files, text, Some(dest))
    }
}

impl Inner {
    fn claim(&self, id: &str, peer: EndpointId, offer: &Offer) -> Result<bool> {
        let hash: [u8; 32] = digest(&SHA256, &serde_json::to_vec(offer)?)
            .as_ref()
            .try_into()
            .unwrap();
        let mut slot = self.invitation.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        let claims = &mut store.state.claims;
        claims.retain(|claim| claim.until > now());
        if let Some(claim) = claims.iter().find(|claim| claim.id == id) {
            return Ok(claim.peer == peer && claim.offer == hash);
        }
        if !slot
            .as_ref()
            .is_some_and(|inv| inv.id == id && inv.issued.elapsed() < LIFETIME)
        {
            return Ok(false);
        }
        claims.push(Claim {
            id: id.to_owned(),
            peer,
            offer: hash,
            until: now() + DAY,
        });
        if let Err(e) = store.save() {
            store.state.claims.pop();
            return Err(e);
        }
        *slot = None;
        Ok(true)
    }

    pub async fn receive_once(self: &Arc<Self>, conn: &Connection) -> Result<()> {
        let peer = conn.remote_id();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let (mut send, mut recv) = tokio::time::timeout_at(deadline, conn.accept_bi()).await??;
        let mut secret = [0; 16];
        tokio::time::timeout_at(deadline, recv.read_exact(&mut secret)).await??;
        let id = code_id(&secret);
        let valid = self
            .invitation
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|inv| inv.id == id && inv.issued.elapsed() < LIFETIME)
            || self
                .store
                .lock()
                .unwrap()
                .state
                .claims
                .iter()
                .any(|claim| claim.id == id && claim.peer == peer && claim.until > now());
        if !valid {
            return reply(
                &mut send,
                &Msg::Reject {
                    reason: INVALID.into(),
                },
            )
            .await;
        }
        let _pending = self.pending();
        proto::write_msg(&mut send, &Msg::Ack).await?;
        let msg = tokio::time::timeout_at(deadline, proto::read_msg(&mut recv)).await??;
        if self.refuses(&msg) {
            return refuse(&mut send).await;
        }
        let Msg::Offer(mut offer) = msg else {
            bail!("expected one transfer");
        };
        if offer.files.is_empty() != offer.text.is_some() || !self.claim(&id, peer, &offer)? {
            return reply(
                &mut send,
                &Msg::Reject {
                    reason: INVALID.into(),
                },
            )
            .await;
        }
        offer.id = id;
        self.receive(conn, send, recv, offer).await
    }
}
