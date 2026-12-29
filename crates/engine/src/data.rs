//! Paired content has one envelope. Native clients use typed adapters for
//! familiar schemas. Any inline schema can instead go to the client's inbox.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Result, ensure};
use iroh::{
    EndpointId,
    endpoint::{Connection, RecvStream, SendStream},
};
use serde::{Deserialize, Serialize};

use crate::{
    Engine, Source,
    continuity::refuse,
    engine::{Inner, REPLY_TIMEOUT, new_id},
    files,
    proto::{self, Data, Msg, Offer, OfferFile, RingReport, RingRequest, content},
    transfer::reply,
};

// Short messages avoid a round trip. Larger ones stay out of JSON and state.json.
const INLINE_THRESHOLD: usize = 256 * 1024;
const MAX_INLINE: usize = 4 * 1024 * 1024;
const MAX_INBOX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ITEMS: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredData {
    peer: EndpointId,
    data: Data,
}

/// A streamed body belongs to the engine until acknowledgement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataBody {
    Bytes(Vec<u8>),
    File(PathBuf),
}

/// Stays in the inbox until the client has saved it and calls
/// [`Engine::acknowledge_data`]. The peer comes from the authenticated link.
#[derive(Clone, PartialEq, Eq)]
pub struct ReceivedData {
    pub peer: EndpointId,
    pub id: String,
    pub capability: String,
    pub payload: DataBody,
    pub replay: bool,
}

impl StoredData {
    fn read(&self, inner: &Inner) -> Option<ReceivedData> {
        Some(ReceivedData {
            peer: self.peer,
            id: self.data.id.clone(),
            capability: self.data.capability.clone(),
            payload: match self.data.stream {
                Some(_) => {
                    DataBody::File(inner.inbox_dir().join(stream_key(self.peer, &self.data)))
                }
                None => DataBody::Bytes(self.data.decode()?),
            },
            replay: self.data.replay,
        })
    }
}

pub(crate) fn receipt(peer: EndpointId, capability: &str, id: &str) -> String {
    format!("data:{peer}:{capability}:{id}")
}

// Only local names ever reach the filesystem. Include the size so a different
// offer cannot resume into an earlier partial body.
fn stream_key(peer: EndpointId, data: &Data) -> String {
    let key = receipt(peer, &data.capability, &data.id);
    let key = format!("{key}:{}", data.stream.unwrap());
    data_encoding::HEXLOWER
        .encode(ring::digest::digest(&ring::digest::SHA256, key.as_bytes()).as_ref())
}

// Retain a fingerprint instead of keeping application data after processing.
fn fingerprint(data: &Data) -> String {
    // As with file transfers, the sender must keep the bytes stable across retries.
    if let Some(size) = data.stream {
        return format!("stream-{size}");
    }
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
                    received(data)
                } else {
                    Msg::not_taken()
                });
            }
        }
    }
    let old = store.state.inbox.iter().find(|item| {
        item.peer == peer && item.data.id == data.id && item.data.capability == data.capability
    })?;
    Some(
        if old.data.stream == data.stream && old.data.payload == data.payload {
            received(data)
        } else {
            Msg::not_taken()
        },
    )
}

fn received(data: &Data) -> Msg {
    if data.stream.is_some() {
        Msg::Done
    } else {
        Msg::Ack
    }
}

impl Engine {
    /// Queue bytes for one paired device. The client owns the payload schema.
    /// Use a fresh name for an incompatible revision.
    pub fn send_data(&self, peer: EndpointId, capability: &str, payload: &[u8]) -> Result<String> {
        ensure!(content::is_name(capability), "Invalid capability name");
        let id = new_id();
        if payload.len() <= INLINE_THRESHOLD {
            let data = Data::new(capability, id.clone(), payload);
            return self.inner.enqueue(peer, id, vec![], None, None, Some(data));
        }
        self.inner.check_takes(&[peer], capability)?;
        let dir = self.spool_dir().join(&id);
        let path = dir.join("body");
        let queue = || {
            fs::create_dir_all(&dir)?;
            crate::store::write_private(&path, payload)?;
            self.queue_stream(peer, capability, id, &path)
        };
        queue().inspect_err(|_| {
            let _ = fs::remove_dir_all(dir);
        })
    }

    /// Keep the file unchanged and readable until delivery. Neither its
    /// path nor its filename is sent.
    pub fn send_data_path(
        &self,
        peer: EndpointId,
        capability: &str,
        path: &Path,
    ) -> Result<String> {
        ensure!(content::is_name(capability), "Invalid capability name");
        self.inner.check_takes(&[peer], capability)?;
        self.queue_stream(peer, capability, new_id(), &path.canonicalize()?)
    }

    fn queue_stream(
        &self,
        peer: EndpointId,
        capability: &str,
        id: String,
        path: &Path,
    ) -> Result<String> {
        let source = Source::open(path, "body".into())?;
        let data = Data::stream(capability, id.clone(), source.size);
        self.inner
            .enqueue(peer, id, vec![source], None, None, Some(data))
    }

    /// Send once, without queuing, waking a phone or replaying a lost reply.
    pub async fn send_live(
        &self,
        peer: EndpointId,
        capability: &str,
        payload: &[u8],
    ) -> Result<()> {
        ensure!(content::is_name(capability), "Invalid capability name");
        self.inner.check_takes(&[peer], capability)?;
        let _pending = self.inner.pending();
        let conn = self.inner.link(peer, false).await?;
        if payload.len() <= INLINE_THRESHOLD {
            let msg = Msg::Data(Data::new(capability, new_id(), payload));
            self.inner.request(&conn, &msg).await
        } else {
            let msg = Msg::Data(Data::stream(capability, new_id(), payload.len() as u64));
            self.inner
                .request_with_body(&conn, &msg, Some(payload))
                .await
        }
    }

    /// Peek without removing anything. A single consumer should drain the inbox.
    pub fn pending_data(&self) -> Vec<ReceivedData> {
        let store = self.inner.store.lock().unwrap();
        store
            .state
            .inbox
            .iter()
            .filter_map(|item| item.read(&self.inner))
            .collect()
    }

    /// Wait without polling. Shutdown wakes a blocked receiver.
    pub async fn next_data(&self) -> Option<ReceivedData> {
        loop {
            let changed = self.inner.inbox_changed.notified();
            if let Some(item) = self.inner.store.lock().unwrap().state.inbox.first() {
                return item.read(&self.inner);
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
        if item.data.stream.is_some() {
            fs::remove_file(self.inner.inbox_dir().join(stream_key(peer, &item.data)))?;
        }
        Ok(())
    }
}

impl Inner {
    pub(crate) fn inbox_dir(&self) -> PathBuf {
        self.config.data_dir.join("inbox")
    }

    // A transfer can outlive a permission change or an unpairing.
    fn accepts_data(&self, store: &crate::store::Store, peer: EndpointId, name: &str) -> bool {
        store.peer(&peer).is_some()
            && store.state.features.allow(name)
            && self.receivable.lock().unwrap().contains(name)
    }

    pub(crate) fn check_inbox(
        &self,
        store: &crate::store::Store,
        peer: EndpointId,
        data: &Data,
    ) -> Option<Msg> {
        if !self.accepts_data(store, peer, &data.capability) {
            return Some(Msg::not_taken());
        }
        if let Some(response) = previous(store, peer, data) {
            return Some(response);
        }
        let inbox = &store.state.inbox;
        let used: usize = inbox.iter().map(|item| item.data.payload.len()).sum();
        if inbox.len() >= MAX_ITEMS || used + data.payload.len() > MAX_INBOX_BYTES {
            return Some(Msg::Reject {
                reason: "The inbox is full.".into(),
                code: Some(crate::proto::CODE_BUSY.into()),
            });
        }
        None
    }

    pub(crate) fn store_data(&self, peer: EndpointId, data: Data) -> Result<Msg> {
        let mut store = self.store.lock().unwrap();
        if let Some(response) = self.check_inbox(&store, peer, &data) {
            return Ok(response);
        }
        let reply = received(&data);
        let mut moved = None;
        if data.stream.is_some() {
            let key = stream_key(peer, &data);
            let dir = self.inbox_dir();
            let from = files::partial_dir(&dir, &key).join("0");
            let to = dir.join(key);
            fs::rename(&from, &to)?;
            moved = Some((from, to));
        }
        store.state.inbox.push(StoredData { peer, data });
        if let Err(e) = store.save() {
            store.state.inbox.pop();
            if let Some((from, to)) = moved {
                let _ = fs::rename(to, from);
            }
            return Err(e);
        }
        self.inbox_changed.notify_one();
        Ok(reply)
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
        if data.stream.is_none()
            && !matches!(
                tokio::time::timeout(REPLY_TIMEOUT, recv.read_chunk(1)).await,
                Ok(Ok(None))
            )
        {
            return refuse(&mut send).await;
        }
        if data.stream.is_none()
            && data.payload.len() > data_encoding::BASE64.encode_len(MAX_INLINE)
        {
            return refuse(&mut send).await;
        }
        let Some(body) = data.decode() else {
            return refuse(&mut send).await;
        };
        if data.stream.is_none() && body.len() > MAX_INLINE {
            return refuse(&mut send).await;
        }

        if !self.accepts_data(&self.store.lock().unwrap(), peer, &data.capability) {
            return refuse(&mut send).await;
        }

        macro_rules! decode {
            ($bytes:expr) => {
                match serde_json::from_slice(&$bytes) {
                    Ok(value) => value,
                    Err(_) => return refuse(&mut send).await,
                }
            };
        }
        let name = data.capability.as_str();
        let raw = self.inbox_names.contains(name);
        if let Some(size) = data.stream {
            match name {
                content::FILE => {
                    let offer = Offer {
                        id: data.id,
                        files: decode!(body),
                        text: None,
                    };
                    let total = offer
                        .files
                        .iter()
                        .try_fold(0u64, |sum, f| sum.checked_add(f.size));
                    if offer.files.is_empty() || total != Some(size) {
                        return refuse(&mut send).await;
                    }
                    return self.receive(conn, send, recv, offer, None).await;
                }
                content::CLIPBOARD_IMAGE => {
                    let image: proto::ClipboardImage = decode!(body);
                    if image.size != size {
                        return refuse(&mut send).await;
                    }
                    return self.receive_image(peer, send, recv, image).await;
                }
                _ if !body.is_empty() => return refuse(&mut send).await,
                _ => {}
            }
        }
        if raw {
            return self.receive_inbox(conn, send, recv, data).await;
        }
        let prior = previous(&self.store.lock().unwrap(), peer, &data);
        if let Some(response) = prior {
            return reply(&mut send, &response).await;
        }
        // A typed handler may need the whole object. Only buffer a stream
        // when that handler actually runs. Inbox bodies go straight to disk.
        let object = async |send: &mut SendStream, recv: &mut RecvStream| {
            let Some(size) = data.stream else {
                return anyhow::Ok(Some(body));
            };
            if size > MAX_INLINE as u64 {
                return Ok(None);
            }
            proto::write_msg(send, &Msg::Accept { offsets: vec![0] }).await?;
            let read = recv.read_to_end(size as usize);
            let Ok(Ok(bytes)) = tokio::time::timeout(REPLY_TIMEOUT, read).await else {
                return Ok(None);
            };
            let valid = bytes.len() as u64 == size
                && self.accepts_data(&self.store.lock().unwrap(), peer, name);
            Ok(valid.then_some(bytes))
        };
        macro_rules! typed {
            () => {
                match object(&mut send, &mut recv).await? {
                    Some(bytes) => decode!(bytes),
                    None => return refuse(&mut send).await,
                }
            };
        }
        match name {
            content::FILE | content::CLIPBOARD_IMAGE => return refuse(&mut send).await,
            content::TEXT => {
                let Some(text) = object(&mut send, &mut recv)
                    .await?
                    .and_then(|b| String::from_utf8(b).ok())
                else {
                    return refuse(&mut send).await;
                };
                let offer = Offer {
                    id: data.id,
                    files: vec![],
                    text: Some(text),
                };
                return self.receive(conn, send, recv, offer, None).await;
            }
            content::CLIPBOARD => self.on_clipboard(peer, typed!(), data.replay),
            content::NOTIFICATION => self.on_notification(peer, typed!()),
            content::NOTIFICATION_DISMISS => self.on_dismiss(peer, typed!()),
            content::NOTIFICATION_ACTION => {
                if let Err(reason) = self.on_action(peer, typed!()).await {
                    return reply(&mut send, &Msg::reject(reason)).await;
                }
            }
            content::CALL => self.on_call(peer, typed!()),
            content::BATTERY => self.on_battery(peer, typed!()),
            content::RING => {
                let RingRequest {
                    id,
                    on,
                    timestamp_ms,
                } = typed!();
                if !crate::ringing::is_current(on, timestamp_ms) {
                    return refuse(&mut send).await;
                }
                self.on_ring(peer, id, on);
            }
            content::RINGING => {
                let RingReport { id, on, problem } = typed!();
                self.on_ringing(peer, id, on, problem);
            }
            _ => return self.receive_inbox(conn, send, recv, data).await,
        }
        reply(&mut send, &received(&data)).await
    }

    async fn receive_inbox(
        self: &Arc<Self>,
        conn: &Connection,
        mut send: SendStream,
        recv: RecvStream,
        data: Data,
    ) -> Result<()> {
        let peer = conn.remote_id();
        let Some(size) = data.stream else {
            return reply(&mut send, &self.store_data(peer, data)?).await;
        };
        let offer = Offer {
            id: stream_key(peer, &data),
            files: vec![OfferFile {
                path: "body".into(),
                size,
                mtime: None,
            }],
            text: None,
        };
        self.receive(conn, send, recv, offer, Some(data)).await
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
    async fn a_typed_handler_accepts_the_same_schema_inline_and_streamed() {
        let (a, b, _home) = crate::engine::tests::paired_engines(DeviceKind::Laptop).await;
        for size in [INLINE_THRESHOLD, INLINE_THRESHOLD + 1] {
            let text = "a".repeat(size);
            a.send_live(b.id(), "text", text.as_bytes()).await.unwrap();
            assert!(b.transfers().iter().any(|t| t.text.as_ref() == Some(&text)));
        }
        assert!(b.pending_data().is_empty());
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test]
    async fn streamed_bytes_require_exact_length_and_current_consent() {
        let (a, b, _home) = crate::engine::tests::paired_engines(DeviceKind::Laptop).await;
        b.set_receivable(&["progress"], true).unwrap();
        let conn = a.inner.link(b.id(), false).await.unwrap();
        for (id, body) in [("trailing", &b"abcd"[..]), ("withdrawn", &b"abc"[..])] {
            let (mut send, mut recv) = conn.open_bi().await.unwrap();
            let data = Msg::Data(Data::stream("progress", id.into(), 3));
            proto::write_msg(&mut send, &data).await.unwrap();
            assert!(
                matches!(proto::read_msg(&mut recv).await, Ok(Msg::Accept{offsets}) if offsets == [0])
            );
            if id == "withdrawn" {
                b.set_receivable(&["progress"], false).unwrap();
            }
            send.write_all(body).await.unwrap();
            send.finish().unwrap();
            assert!(matches!(
                proto::read_msg(&mut recv).await,
                Ok(Msg::Reject { .. })
            ));
            assert!(b.pending_data().is_empty());
        }
        assert!(conn.close_reason().is_none());
        a.shutdown().await;
        b.shutdown().await;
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
