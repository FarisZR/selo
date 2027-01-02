//! Paired content has one envelope. Native clients use typed adapters for
//! familiar schemas. Other declared schemas go to the client's inbox.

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
use serde_json::Value;

use crate::{
    Engine, Source,
    continuity::refuse,
    engine::{Inner, new_id},
    files,
    proto::{self, Data, Msg, Offer, OfferFile, RingReport, RingRequest, content},
    transfer::reply,
};

const MAX_OBJECT: u64 = 4 * 1024 * 1024;
const MAX_METADATA: usize = 16 * 1024;
const MAX_ITEMS: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredData {
    peer: EndpointId,
    data: Data,
    digest: String,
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
    pub metadata: Value,
    pub replay: bool,
}

impl StoredData {
    fn read(self, inner: &Inner) -> Option<ReceivedData> {
        let path = inner.inbox_dir().join(stream_key(self.peer, &self.data));
        let payload = if self.data.waits_for_accept() {
            DataBody::File(path)
        } else {
            DataBody::Bytes(fs::read(path).ok()?)
        };
        Some(ReceivedData {
            peer: self.peer,
            id: self.data.id,
            capability: self.data.capability,
            metadata: self.data.metadata,
            payload,
            replay: self.data.replay,
        })
    }
}

// Recovery can find a body committed before a crash, or left behind
// after an acknowledgement. Only sweep names owned by the inbox.
pub(crate) fn clean_inbox(root: &Path, items: &[StoredData]) {
    let dir = root.join("inbox");
    let Ok(files) = fs::read_dir(&dir) else {
        return;
    };
    files::clean_partials(&dir);
    let kept: std::collections::HashSet<_> = items
        .iter()
        .map(|item| stream_key(item.peer, &item.data))
        .collect();
    for file in files.flatten() {
        let name = file.file_name();
        let Some(name) = name.to_str() else { continue };
        let key = name.strip_suffix(".tmp").unwrap_or(name);
        if key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()) && !kept.contains(name) {
            let _ = fs::remove_file(file.path());
        }
    }
}

pub(crate) fn receipt(peer: EndpointId, capability: &str, id: &str) -> String {
    format!("data:{peer}:{capability}:{id}")
}

// Only local names ever reach the filesystem. Include the size so a different
// offer cannot resume into an earlier partial body.
fn stream_key(peer: EndpointId, data: &Data) -> String {
    let key = receipt(peer, &data.capability, &data.id);
    let key = format!("{key}:{}:{}", data.size, data.metadata);
    data_encoding::HEXLOWER
        .encode(ring::digest::digest(&ring::digest::SHA256, key.as_bytes()).as_ref())
}

// Retain a fingerprint instead of keeping application data after processing.
fn fingerprint(data: &Data) -> String {
    // As with file transfers, the sender must keep the bytes stable across retries.
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    hash.update(&data.size.to_be_bytes());
    hash.update(data.metadata.to_string().as_bytes());
    hash.update(&data.body);
    data_encoding::HEXLOWER.encode(hash.finish().as_ref())
}

// A retry may arrive after the client switched between typed and byte handlers.
fn previous(store: &crate::store::Store, peer: EndpointId, data: &Data) -> Option<Msg> {
    let mut receipts = store.completed(&data.capability).rev().peekable();
    if receipts.peek().is_none() && store.state.inbox.is_empty() {
        return None;
    }
    let key = receipt(peer, &data.capability, &data.id);
    let matches = |digest: &str| {
        if digest == fingerprint(data) {
            received(data)
        } else {
            Msg::not_taken()
        }
    };
    for done in receipts {
        if done == &key {
            return Some(Msg::Done);
        }
        if let Some(hash) = done.strip_prefix(&key).and_then(|s| s.strip_prefix(':')) {
            return Some(matches(hash));
        }
    }
    let item = store.state.inbox.iter().find(|item| {
        item.peer == peer && item.data.id == data.id && item.data.capability == data.capability
    })?;
    Some(matches(&item.digest))
}

pub(crate) fn received(data: &Data) -> Msg {
    if data.waits_for_accept() {
        Msg::Done
    } else {
        Msg::Ack
    }
}

fn check_metadata(metadata: &Value) -> Result<()> {
    ensure!(
        metadata.is_null() || serde_json::to_vec(metadata)?.len() <= MAX_METADATA,
        "Metadata too large"
    );
    Ok(())
}

impl Engine {
    /// Queue bytes for one paired device. The client owns the payload schema.
    /// Use a fresh name for an incompatible revision.
    pub fn send_data(&self, peer: EndpointId, capability: &str, payload: &[u8]) -> Result<String> {
        self.send_data_with_metadata(peer, capability, payload, Value::Null)
    }

    pub fn send_data_with_metadata(
        &self,
        peer: EndpointId,
        capability: &str,
        payload: &[u8],
        metadata: Value,
    ) -> Result<String> {
        self.inner.check_data_target(peer, capability)?;
        check_metadata(&metadata)?;
        let id = new_id();
        let dir = self.spool_dir().join(&id);
        let path = dir.join("body");
        let queue = || {
            fs::create_dir_all(&dir)?;
            crate::store::write_private(&path, payload)?;
            self.queue_data(peer, capability, id, &path, metadata, false)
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
        self.send_data_path_with_metadata(peer, capability, path, Value::Null)
    }

    pub fn send_data_path_with_metadata(
        &self,
        peer: EndpointId,
        capability: &str,
        path: &Path,
        metadata: Value,
    ) -> Result<String> {
        self.inner.check_data_target(peer, capability)?;
        check_metadata(&metadata)?;
        self.queue_data(
            peer,
            capability,
            new_id(),
            &path.canonicalize()?,
            metadata,
            true,
        )
    }

    fn queue_data(
        &self,
        peer: EndpointId,
        capability: &str,
        id: String,
        path: &Path,
        metadata: Value,
        resume: bool,
    ) -> Result<String> {
        let source = Source::open(path, "body".into())?;
        let mut data = Data::stream(capability, id.clone(), source.size);
        data.resume = resume;
        data.metadata = metadata;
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
        self.send_live_with_metadata(peer, capability, payload, Value::Null)
            .await
    }

    pub async fn send_live_with_metadata(
        &self,
        peer: EndpointId,
        capability: &str,
        payload: &[u8],
        metadata: Value,
    ) -> Result<()> {
        self.inner.check_data_target(peer, capability)?;
        check_metadata(&metadata)?;
        let _pending = self.inner.pending();
        let conn = self.inner.link(peer, false).await?;
        let mut data = Data::new(capability, new_id(), vec![]);
        data.size = payload.len() as u64;
        data.metadata = metadata;
        self.inner
            .request_with_body(&conn, &Msg::Data(data), payload)
            .await
    }

    /// Peek without removing anything. A single consumer should drain the inbox.
    pub fn pending_data(&self) -> Vec<ReceivedData> {
        let items = self.inner.store.lock().unwrap().state.inbox.clone();
        items
            .into_iter()
            .filter_map(|item| item.read(&self.inner))
            .collect()
    }

    /// Wait without polling. Shutdown wakes a blocked receiver.
    pub async fn next_data(&self) -> Option<ReceivedData> {
        loop {
            let changed = self.inner.inbox_changed.notified();
            let item = self
                .inner
                .store
                .lock()
                .unwrap()
                .state
                .inbox
                .first()
                .cloned();
            if let Some(item) = item {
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
        let item = store.state.inbox.remove(index);
        let key = receipt(peer, capability, id);
        if let Err(e) = store.complete_and_save(capability, &format!("{key}:{}", item.digest)) {
            store.state.inbox.insert(index, item);
            return Err(e);
        }
        let path = self.inner.inbox_dir().join(stream_key(peer, &item.data));
        if let Err(e) = fs::remove_file(path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%e, "will retry inbox cleanup on startup");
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
        if store.state.inbox.len() >= MAX_ITEMS {
            return Some(Msg::Reject {
                reason: "The inbox is full.".into(),
                code: Some(crate::proto::CODE_BUSY.into()),
            });
        }
        None
    }

    pub(crate) fn store_data(&self, peer: EndpointId, mut data: Data, key: String) -> Result<Msg> {
        let mut store = self.store.lock().unwrap();
        if let Some(response) = self.check_inbox(&store, peer, &data) {
            return Ok(response);
        }
        let reply = received(&data);
        let dir = self.inbox_dir();
        let from = files::partial_dir(&dir, &key).join("0");
        let to = dir.join(key);
        let streamed = data.waits_for_accept();
        if streamed {
            fs::rename(&from, &to)?;
        } else {
            fs::create_dir_all(&dir)?;
            crate::store::write_private(&to, &data.body)?;
        }
        let digest = fingerprint(&data);
        data.body = vec![];
        store.state.inbox.push(StoredData { peer, data, digest });
        if let Err(e) = store.save() {
            store.state.inbox.pop();
            if streamed {
                let _ = fs::rename(to, from);
            } else {
                let _ = fs::remove_file(to);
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
        mut data: Data,
    ) -> Result<()> {
        let peer = conn.remote_id();
        let _pending = self.pending();
        let name = data.capability.as_str();
        if !data.valid() || !self.accepts_data(&self.store.lock().unwrap(), peer, name) {
            return refuse(&mut send).await;
        }
        let deferred = data.waits_for_accept();
        let raw = self.inbox_names.contains(name);
        let stream_handler = !raw && matches!(name, content::FILE | content::CLIPBOARD_IMAGE);
        if !stream_handler {
            if check_metadata(&data.metadata).is_err() {
                return refuse(&mut send).await;
            }
            if !deferred {
                let Some(bytes) = self
                    .read_object(peer, &data, MAX_OBJECT, &mut send, &mut recv)
                    .await?
                else {
                    return refuse(&mut send).await;
                };
                data.body = bytes;
            }
        }
        if raw {
            return self.receive_inbox(conn, send, recv, data).await;
        }
        let prior = previous(&self.store.lock().unwrap(), peer, &data);
        if let Some(response) = prior {
            return reply(&mut send, &response).await;
        }
        // Only a typed handler needs a whole object. Inbox streams stay on disk.
        macro_rules! object {
            () => {
                if deferred {
                    let Some(bytes) = self
                        .read_object(peer, &data, MAX_OBJECT, &mut send, &mut recv)
                        .await?
                    else {
                        return refuse(&mut send).await;
                    };
                    bytes
                } else {
                    std::mem::take(&mut data.body)
                }
            };
        }
        macro_rules! typed {
            () => {
                match serde_json::from_slice(&object!()) {
                    Ok(value) => value,
                    Err(_) => return refuse(&mut send).await,
                }
            };
        }
        match name {
            content::FILE => {
                let Ok(files) = serde_json::from_value::<Vec<OfferFile>>(data.metadata) else {
                    return refuse(&mut send).await;
                };
                let total = files
                    .iter()
                    .try_fold(0u64, |sum, f| sum.checked_add(f.size));
                if files.is_empty() || total != Some(data.size) {
                    return refuse(&mut send).await;
                }
                let offer = Offer {
                    eager: !deferred,
                    id: data.id,
                    files,
                    text: None,
                };
                return self.receive(conn, send, recv, offer, None).await;
            }
            content::CLIPBOARD_IMAGE => {
                let Ok(image) = serde_json::from_value::<proto::ClipboardImage>(std::mem::take(
                    &mut data.metadata,
                )) else {
                    return refuse(&mut send).await;
                };
                if image.size != data.size {
                    return refuse(&mut send).await;
                }
                return self.receive_image(peer, send, recv, image, &data).await;
            }
            content::TEXT => {
                let Ok(text) = String::from_utf8(object!()) else {
                    return refuse(&mut send).await;
                };
                let offer = Offer {
                    eager: !deferred,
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
            content::MEDIA => self.on_media(peer, typed!()),
            content::MEDIA_CONTROL => {
                let control = typed!();
                // Nobody wants a pause from an hour ago.
                if data.queued || data.replay || !self.on_media_control(peer, control) {
                    return refuse(&mut send).await;
                }
            }
            content::RING => {
                let RingRequest {
                    id,
                    on,
                    timestamp_ms,
                } = typed!();
                if (data.queued || data.replay) && !crate::ringing::is_current(on, timestamp_ms) {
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

    pub(crate) async fn read_object(
        &self,
        peer: EndpointId,
        data: &Data,
        limit: u64,
        send: &mut SendStream,
        recv: &mut RecvStream,
    ) -> Result<Option<Vec<u8>>> {
        if data.size > limit {
            return Ok(None);
        }
        if data.waits_for_accept() {
            proto::write_msg(send, &Msg::Accept { offsets: vec![0] }).await?;
        }
        // A timeout or reset must be retryable. Only malformed bodies get a refusal.
        let read = async {
            let mut bytes = vec![0; data.size as usize];
            recv.read_exact(&mut bytes).await?;
            let end = recv.read_chunk(1).await?.is_none();
            anyhow::Ok(end.then_some(bytes))
        };
        let bytes = tokio::time::timeout(crate::continuity::BODY_TIMEOUT, read).await??;
        Ok(
            bytes
                .filter(|_| self.accepts_data(&self.store.lock().unwrap(), peer, &data.capability)),
        )
    }

    async fn receive_inbox(
        self: &Arc<Self>,
        conn: &Connection,
        mut send: SendStream,
        recv: RecvStream,
        data: Data,
    ) -> Result<()> {
        let peer = conn.remote_id();
        let key = stream_key(peer, &data);
        if !data.waits_for_accept() {
            return reply(&mut send, &self.store_data(peer, data, key)?).await;
        }
        let offer = Offer {
            eager: false,
            id: key,
            files: vec![OfferFile {
                path: "body".into(),
                size: data.size,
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
            mark: None,
            network: Network::Local,
            resident: false,
        };
        let a = Engine::start(config("A")).await.unwrap();
        let b = Engine::start_with_inbox(config("B"), &["text".into(), "clipboard".into()])
            .await
            .unwrap();
        a.pair(&b.start_pairing().await.unwrap()).await.unwrap();
        let link = a.inner.link(b.id(), false).await.unwrap();
        let msg = Msg::Data(Data::new("text", "one".into(), b"once".to_vec()));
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
        for size in [proto::EAGER_LIMIT as usize, proto::EAGER_LIMIT as usize + 1] {
            let text = "a".repeat(size);
            a.send_live(b.id(), "text", text.as_bytes()).await.unwrap();
            assert!(b.transfers().iter().any(|t| t.text.as_ref() == Some(&text)));
        }
        assert!(b.pending_data().is_empty());
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test]
    async fn an_interrupted_text_body_can_retry_on_the_same_link() {
        let (a, b, _home) = crate::engine::tests::paired_engines(DeviceKind::Laptop).await;
        let conn = a.inner.link(b.id(), false).await.unwrap();
        let msg = Msg::Data(Data::stream("text", "partial".into(), 5));
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        proto::write_msg(&mut send, &msg).await.unwrap();
        assert!(matches!(
            proto::read_msg(&mut recv).await,
            Ok(Msg::Accept { .. })
        ));
        send.write_all(b"he").await.unwrap();
        send.finish().unwrap();
        // A refusal would cause the sender to delete the queued copy.
        assert!(proto::read_msg(&mut recv).await.is_err());
        assert!(b.transfers().is_empty());
        a.inner
            .request_with_body(&conn, &msg, b"hello")
            .await
            .unwrap();
        assert_eq!(b.transfers()[0].text.as_deref(), Some("hello"));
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
        let data = Msg::Data(Data::new("progress", "p1".into(), vec![]));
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
