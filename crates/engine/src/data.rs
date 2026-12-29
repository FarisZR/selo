//! Paired content has one envelope. Native clients use typed adapters for
//! familiar schemas. Any inline schema can instead go to the client's inbox.

use std::sync::Arc;

use anyhow::{Result, ensure};
use iroh::{
    EndpointId,
    endpoint::{Connection, RecvStream, SendStream},
};
use serde::{Deserialize, Serialize};

use crate::{
    Engine,
    continuity::refuse,
    engine::{Inner, REPLY_TIMEOUT, new_id},
    proto::{Data, Msg, Offer, RingReport, RingRequest, content},
    transfer::reply,
};

/// Inline data fits in a single frame, even after Base64 encoding.
pub const MAX_DATA: usize = 4 * 1024 * 1024;
const MAX_INBOX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ITEMS: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredData {
    peer: EndpointId,
    data: Data,
}

/// Stays in the inbox until the client has saved it and calls
/// [`Engine::acknowledge_data`]. The peer comes from the authenticated link.
#[derive(Clone, PartialEq, Eq)]
pub struct ReceivedData {
    pub peer: EndpointId,
    pub id: String,
    pub capability: String,
    pub payload: Vec<u8>,
    pub replay: bool,
}

impl StoredData {
    fn read(&self) -> Option<ReceivedData> {
        Some(ReceivedData {
            peer: self.peer,
            id: self.data.id.clone(),
            capability: self.data.capability.clone(),
            payload: self.data.decode()?,
            replay: self.data.replay,
        })
    }
}

pub(crate) fn receipt(peer: EndpointId, capability: &str, id: &str) -> String {
    format!("data:{peer}:{capability}:{id}")
}

// Retain a fingerprint instead of keeping application data after processing.
fn fingerprint(data: &Data) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, data.payload.as_bytes());
    data_encoding::HEXLOWER.encode(digest.as_ref())
}

// A retry may arrive after the client switched between typed and byte handlers.
fn previous(store: &crate::store::Store, peer: EndpointId, data: &Data) -> Option<Msg> {
    if !store.state.completed.is_empty() {
        let key = receipt(peer, &data.capability, &data.id);
        for done in store.state.completed.iter().rev() {
            if done == &key {
                return Some(Msg::Done);
            }
            if let Some(hash) = done.strip_prefix(&key).and_then(|s| s.strip_prefix(':')) {
                return Some(if hash == fingerprint(data) {
                    Msg::Ack
                } else {
                    Msg::not_taken()
                });
            }
        }
    }
    let old = store.state.inbox.iter().find(|item| {
        item.peer == peer && item.data.id == data.id && item.data.capability == data.capability
    })?;
    Some(if old.data.payload == data.payload {
        Msg::Ack
    } else {
        Msg::not_taken()
    })
}

impl Engine {
    /// Queue bytes for one paired device. The client owns the payload schema.
    /// Use a fresh name for an incompatible revision.
    pub fn send_data(&self, peer: EndpointId, capability: &str, payload: &[u8]) -> Result<String> {
        ensure!(content::is_name(capability), "Invalid capability name");
        ensure!(payload.len() <= MAX_DATA, "Send up to 4 MB at a time");
        let id = new_id();
        let data = Data::new(capability, id.clone(), payload);
        self.inner.enqueue(peer, id, vec![], None, None, Some(data))
    }

    /// Send once, without queuing, waking a phone or replaying a lost reply.
    pub async fn send_live(
        &self,
        peer: EndpointId,
        capability: &str,
        payload: &[u8],
    ) -> Result<()> {
        ensure!(content::is_name(capability), "Invalid capability name");
        ensure!(payload.len() <= MAX_DATA, "Send up to 4 MB at a time");
        self.inner.check_takes(&[peer], capability)?;
        let _pending = self.inner.pending();
        let conn = self.inner.link(peer, false).await?;
        let msg = Msg::Data(Data::new(capability, new_id(), payload));
        self.inner.request(&conn, &msg).await
    }

    /// Peek without removing anything. A single consumer should drain the inbox.
    pub fn pending_data(&self) -> Vec<ReceivedData> {
        let store = self.inner.store.lock().unwrap();
        store
            .state
            .inbox
            .iter()
            .filter_map(StoredData::read)
            .collect()
    }

    /// Wait without polling. Shutdown wakes a blocked receiver.
    pub async fn next_data(&self) -> Option<ReceivedData> {
        loop {
            let changed = self.inner.inbox_changed.notified();
            if let Some(item) = self.inner.store.lock().unwrap().state.inbox.first() {
                return item.read();
            }
            self.inner.shutdown.run_until_cancelled(changed).await?;
        }
    }

    /// Remove only this delivery, after handling it successfully.
    pub fn acknowledge_data(&self, peer: EndpointId, capability: &str, id: &str) -> Result<()> {
        let mut store = self.inner.store.lock().unwrap();
        let Some(index) = store.state.inbox.iter().position(|item| {
            item.peer == peer && item.data.capability == capability && item.data.id == id
        }) else {
            return Ok(());
        };
        let old = store.state.completed.clone();
        let item = store.state.inbox.remove(index);
        let key = receipt(peer, capability, id);
        store.complete(&format!("{key}:{}", fingerprint(&item.data)));
        if let Err(e) = store.save() {
            store.state.inbox.insert(index, item);
            store.state.completed = old;
            return Err(e);
        }
        Ok(())
    }
}

impl Inner {
    fn store_data(&self, peer: EndpointId, data: Data) -> Result<Msg> {
        let mut store = self.store.lock().unwrap();
        let names = self.receivable.lock().unwrap();
        // Withdrawal and unpairing must win even if decoding already started.
        if store.peer(&peer).is_none()
            || !names.contains(&data.capability)
            || !store.state.features.allow(&data.capability)
        {
            return Ok(Msg::not_taken());
        }
        if let Some(response) = previous(&store, peer, &data) {
            return Ok(response);
        }
        let inbox = &mut store.state.inbox;
        let used: usize = inbox.iter().map(|item| item.data.payload.len()).sum();
        if inbox.len() >= MAX_ITEMS || used + data.payload.len() > MAX_INBOX_BYTES {
            return Ok(Msg::Reject {
                reason: "The inbox is full.".into(),
                code: Some(crate::proto::CODE_BUSY.into()),
            });
        }
        inbox.push(StoredData { peer, data });
        if let Err(e) = store.save() {
            store.state.inbox.pop();
            return Err(e);
        }
        self.inbox_changed.notify_one();
        Ok(Msg::Ack)
    }

    pub async fn receive_data(
        self: &Arc<Self>,
        conn: &Connection,
        mut send: SendStream,
        mut recv: RecvStream,
        data: Data,
    ) -> Result<()> {
        let peer = conn.remote_id();
        let _pending = self.pending();
        if !data.valid() || !self.takes(&data.capability) {
            return refuse(&mut send).await;
        }
        if !data.stream
            && !matches!(
                tokio::time::timeout(REPLY_TIMEOUT, recv.read_to_end(0)).await,
                Ok(Ok(_))
            )
        {
            return refuse(&mut send).await;
        }
        if !data.stream && data.payload.len() > data_encoding::BASE64.encode_len(MAX_DATA) {
            return refuse(&mut send).await;
        }
        let Some(body) = data.decode() else {
            return refuse(&mut send).await;
        };
        if !data.stream && body.len() > MAX_DATA {
            return refuse(&mut send).await;
        }

        // Waiting for the sender to finish can outlive a permission change.
        if self.store.lock().unwrap().peer(&peer).is_none() || !self.takes(&data.capability) {
            return refuse(&mut send).await;
        }

        // Every adapter decodes only after the common capability check.
        macro_rules! decode {
            () => {
                match serde_json::from_slice(&body) {
                    Ok(value) => value,
                    Err(_) => return refuse(&mut send).await,
                }
            };
        }
        let name = data.capability.as_str();
        let raw = self.inbox_names.contains(name);
        if data.stream {
            match name {
                content::FILE if !raw => {
                    let offer = Offer {
                        id: data.id,
                        files: decode!(),
                        text: None,
                    };
                    if offer.files.is_empty() {
                        return refuse(&mut send).await;
                    }
                    return self.receive(conn, send, recv, offer).await;
                }
                content::CLIPBOARD_IMAGE if !raw => {
                    let image = decode!();
                    return self.receive_image(peer, send, recv, image).await;
                }
                _ => return refuse(&mut send).await,
            }
        }
        if raw {
            return reply(&mut send, &self.store_data(peer, data)?).await;
        }
        let prior = previous(&self.store.lock().unwrap(), peer, &data);
        if let Some(response) = prior {
            return reply(&mut send, &response).await;
        }
        match name {
            content::FILE | content::CLIPBOARD_IMAGE => return refuse(&mut send).await,
            content::TEXT => {
                let Ok(text) = String::from_utf8(body) else {
                    return refuse(&mut send).await;
                };
                let offer = Offer {
                    id: data.id,
                    files: vec![],
                    text: Some(text),
                };
                return self.receive(conn, send, recv, offer).await;
            }
            content::CLIPBOARD => self.on_clipboard(peer, decode!(), data.replay),
            content::NOTIFICATION => self.on_notification(peer, decode!()),
            content::NOTIFICATION_DISMISS => self.on_dismiss(peer, decode!()),
            content::NOTIFICATION_ACTION => {
                if let Err(reason) = self.on_action(peer, decode!()).await {
                    return reply(&mut send, &Msg::reject(reason)).await;
                }
            }
            content::CALL => self.on_call(peer, decode!()),
            content::BATTERY => self.on_battery(peer, decode!()),
            content::RING => {
                let RingRequest {
                    id,
                    on,
                    timestamp_ms,
                } = decode!();
                if !crate::ringing::is_current(on, timestamp_ms) {
                    return refuse(&mut send).await;
                }
                self.on_ring(peer, id, on);
            }
            content::RINGING => {
                let RingReport { id, on, problem } = decode!();
                self.on_ringing(peer, id, on, problem);
            }
            _ => return reply(&mut send, &self.store_data(peer, data)?).await,
        }
        reply(&mut send, &Msg::Ack).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, DeviceKind, Network, proto};

    #[tokio::test]
    async fn a_retry_after_switching_handlers_still_has_one_recipient() {
        let home = tempfile::tempdir().unwrap();
        let config = |name: &str| Config {
            data_dir: home.path().join(name).join("state"),
            download_dir: home.path().join(name).join("downloads"),
            default_name: name.into(),
            kind: DeviceKind::Tablet,
            receives: vec!["text".into(), "clipboard".into()],
            network: Network::Local,
            resident: false,
        };
        let a = Engine::start(config("A")).await.unwrap();
        let b = Engine::start_with_inbox(config("B"), &["text".into(), "clipboard".into()])
            .await
            .unwrap();
        a.pair(&b.start_pairing().await.unwrap()).await.unwrap();
        let link = a.inner.link(b.id(), false).await.unwrap();
        let msg = Msg::Data(Data::new("text", "one".into(), b"once"));
        a.inner.request(&link, &msg).await.unwrap();

        // A live update and a reconnect replay race with the same delivery ID.
        a.send_clipboard_now("copy".into(), None, true)
            .await
            .unwrap();
        let copy = a.inner.clipboard_for_greeting(&b.id()).unwrap();
        let mut replay = Data::json_with_id("clipboard", copy.id.clone(), &copy);
        replay.replay = true;
        a.inner.request(&link, &Msg::Data(replay)).await.unwrap();
        assert_eq!(b.pending_data().len(), 2);

        b.shutdown().await;
        let typed = Engine::start(config("B")).await.unwrap();
        // Reconnecting from the restarted endpoint refreshes its changed port.
        typed.inner.link(a.id(), false).await.unwrap();
        let link = a.inner.link(typed.id(), false).await.unwrap();
        a.inner.request(&link, &msg).await.unwrap();
        assert!(typed.transfers().is_empty());
        typed.acknowledge_data(a.id(), "text", "one").unwrap();
        a.inner.request(&link, &msg).await.unwrap();
        assert!(typed.transfers().is_empty());
        assert_eq!(typed.pending_data().len(), 1);
        a.shutdown().await;
        typed.shutdown().await;
    }

    #[tokio::test]
    async fn a_late_or_incomplete_delivery_cannot_bypass_withdrawal() {
        let (a, b, _home) = crate::engine::tests::paired_engines(DeviceKind::Laptop).await;
        b.set_receivable(&["progress"], true).unwrap();
        let conn = a.inner.link(b.id(), false).await.unwrap();
        let data = Msg::Data(Data::new("progress", "p1".into(), b""));
        for trailing in [true, false] {
            let (mut send, mut recv) = conn.open_bi().await.unwrap();
            proto::write_msg(&mut send, &data).await.unwrap();
            if trailing {
                send.write_all(b"extra").await.unwrap();
            } else {
                b.set_receivable(&["progress"], false).unwrap();
            }
            send.finish().unwrap();
            assert!(
                matches!(proto::read_msg(&mut recv).await, Ok(Msg::Reject { code: Some(code), .. }) if code == proto::CODE_NOT_TAKEN)
            );
            assert!(b.pending_data().is_empty());
        }
        assert!(conn.close_reason().is_none());
        a.shutdown().await;
        b.shutdown().await;
    }
}
