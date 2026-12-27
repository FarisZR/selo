//! Clipboard, notifications and calls. Unlike a transfer, none of these is
//! worth a queue: each device gets one attempt, over whatever costs it least.

use std::{
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use iroh::{EndpointId, endpoint::Connection};
use ring::digest::{SHA256, digest};
use tracing::{debug, info, warn};

use crate::{
    CallEvent, ClipboardEvent, Engine, Event, NotificationEvent,
    engine::{Inner, NotPaired, REPLY_TIMEOUT, new_id},
    proto::{
        self, CallAlert, CallPhase, Clipboard, Features, Msg, RemoteNotification, Wake,
        WakePayload, clamp,
    },
    wake::Urgency,
};

const MAX_CLIPBOARD: usize = 256 * 1024;
/// Push services take 4096 bytes, and encryption and headers need some.
const MAX_INLINE: usize = 3200;

#[derive(Default)]
pub(crate) struct Continuity {
    clipboard: Mutex<Option<LastClipboard>>,
    ended_call: Mutex<Option<String>>,
}

struct LastClipboard {
    event: ClipboardEvent,
    /// Setting the system clipboard reports it as a new copy. Recognising the
    /// text is what keeps two devices from sending it back and forth.
    hash: [u8; 32],
}

/// The same news in both forms it can travel in.
struct Parcel {
    msg: Msg,
    push: WakePayload,
    urgency: Urgency,
    /// Worth waking a phone and connecting to it if a push cannot hold it.
    insist: bool,
}

impl Engine {
    pub fn features(&self) -> Features {
        self.inner.features()
    }

    pub fn set_features(&self, features: Features) {
        {
            let mut store = self.inner.store.lock().unwrap();
            store.state.features = features;
            store.save_logged();
        }
        self.inner.emit(Event::FeaturesChanged(features));
        self.inner.greet_linked();
    }

    /// What this device shares automatically with `id`.
    pub fn peer_features(&self, id: EndpointId) -> Result<Features> {
        let store = self.inner.store.lock().unwrap();
        Ok(store.peer(&id).context("this device is not paired")?.share)
    }

    /// Sets what this device shares automatically with `id`.
    pub fn set_peer_features(&self, id: EndpointId, share: Features) -> Result<()> {
        {
            let mut store = self.inner.store.lock().unwrap();
            store
                .peer_mut(&id)
                .context("this device is not paired")?
                .share = share;
            store.save_logged();
        }
        self.inner.emit(Event::PeersChanged);
        Ok(())
    }

    /// Shares copied text with `targets`, or with every device. `explicit`
    /// means that the user asked for it, rather than just copied something.
    pub fn set_clipboard(
        &self,
        text: String,
        targets: Option<Vec<EndpointId>>,
        explicit: bool,
    ) -> Result<()> {
        let Some((targets, parcel, bytes)) = self.prepare_clipboard(text, targets, explicit)?
        else {
            return Ok(());
        };
        let target_count = targets.len();
        self.inner.fan_out(targets, parcel);
        info!(targets = target_count, bytes, explicit, "clipboard sent");
        Ok(())
    }

    /// Shares copied text and waits for each peer's delivery result, returning
    /// how many peers received it.
    pub async fn send_clipboard_now(
        &self,
        text: String,
        targets: Option<Vec<EndpointId>>,
        explicit: bool,
    ) -> Result<usize> {
        let Some((targets, parcel, bytes)) = self.prepare_clipboard(text, targets, explicit)?
        else {
            return Ok(0);
        };
        let target_count = targets.len();
        let parcel = Arc::new(parcel);
        let mut set = tokio::task::JoinSet::new();
        for id in targets {
            let (inner, parcel, pending) =
                (self.inner.clone(), parcel.clone(), self.inner.pending());
            set.spawn(async move {
                let _pending = pending;
                match inner.deliver(id, &parcel).await {
                    Ok(()) => true,
                    Err(e) => {
                        warn!(peer = %id.fmt_short(), "clipboard not delivered: {e:#}");
                        false
                    }
                }
            });
        }
        let mut delivered = 0;
        while let Some(res) = set.join_next().await {
            if matches!(res, Ok(true)) {
                delivered += 1;
            }
        }
        info!(
            targets = target_count,
            delivered, bytes, explicit, "clipboard sent"
        );
        Ok(delivered)
    }

    fn prepare_clipboard(
        &self,
        text: String,
        targets: Option<Vec<EndpointId>>,
        explicit: bool,
    ) -> Result<Option<(Vec<EndpointId>, Parcel, usize)>> {
        if !is_shareable(&text) || (!explicit && !self.features().clipboard) {
            return Ok(None);
        }
        let targets = match targets {
            Some(ids) => {
                self.inner.check_paired(&ids)?;
                ids
            }
            None if explicit => self.inner.peer_ids(),
            None => self.inner.targets_for(|f| f.clipboard),
        };
        if targets.is_empty() && !explicit {
            return Ok(None);
        }
        let from_name = self.name();
        let hash = hash(&text);
        let item = {
            let mut last = self.inner.continuity.clipboard.lock().unwrap();
            if !explicit && last.as_ref().is_some_and(|l| l.hash == hash) {
                return Ok(None);
            }
            // Later than what it replaces, even if another clock is ahead.
            let after = last.as_ref().map_or(0, |l| l.event.item.timestamp_ms);
            let item = Clipboard {
                id: new_id(),
                text,
                timestamp_ms: now_ms().max(after.saturating_add(1)),
                origin: self.id(),
            };
            *last = Some(LastClipboard {
                event: ClipboardEvent {
                    peer: self.id(),
                    peer_name: from_name.clone(),
                    item: item.clone(),
                },
                hash,
            });
            item
        };
        let bytes = item.text.len();
        Ok(Some((
            targets,
            Parcel {
                msg: Msg::Clipboard(item.clone()),
                push: WakePayload::Clipboard { from_name, item },
                urgency: Urgency::High,
                insist: explicit,
            },
            bytes,
        )))
    }

    /// The last text copied here or received, whichever is newer.
    pub fn latest_clipboard(&self) -> Option<ClipboardEvent> {
        self.inner.latest_clipboard()
    }

    /// Shows a notification of this device on all others.
    pub fn push_notification(&self, notification: RemoteNotification) {
        if !self.features().notifications {
            return;
        }
        let targets = self.inner.targets_for(|f| f.notifications);
        if targets.is_empty() {
            return;
        }
        let notification = notification.clamped();
        self.inner.fan_out(
            targets,
            Parcel {
                msg: Msg::Notification(notification.clone()),
                push: WakePayload::Notification {
                    from_name: self.name(),
                    notification,
                },
                urgency: Urgency::Normal,
                insist: false,
            },
        );
    }

    /// Tells `peer` that its notification was dismissed here.
    pub fn dismiss_notification(&self, peer: EndpointId, id: String) {
        self.inner.fan_out(
            vec![peer],
            Parcel {
                msg: Msg::NotificationDismiss { id: id.clone() },
                push: WakePayload::NotificationDismiss { id },
                urgency: Urgency::Normal,
                insist: false,
            },
        );
    }

    /// Tells all other devices that this one is ringing, or stopped.
    pub fn push_call(&self, call: CallAlert) {
        self.send_call(call, None);
    }

    /// Clear a ringing alert on a device before turning off its call sharing.
    pub fn end_call_on(&self, peer: EndpointId, id: String) {
        self.send_call(
            CallAlert {
                id,
                caller: String::new(),
                app: String::new(),
                phase: CallPhase::Ended,
                timestamp_ms: now_ms(),
            },
            Some(peer),
        );
    }

    fn send_call(&self, call: CallAlert, only: Option<EndpointId>) {
        if !self.features().calls {
            return;
        }
        let mut targets = self.inner.targets_for(|f| f.calls);
        if let Some(peer) = only {
            targets.retain(|id| *id == peer);
        }
        if targets.is_empty() {
            return;
        }
        let call = call.clamped();
        let phase = call.phase;
        let target_count = targets.len();
        self.inner.fan_out(
            targets,
            Parcel {
                msg: Msg::Call(call.clone()),
                push: WakePayload::Call {
                    from_name: self.name(),
                    call,
                },
                urgency: Urgency::High,
                insist: false,
            },
        );
        info!(targets = target_count, ?phase, "call alert sent");
    }
}

impl Inner {
    fn features(&self) -> Features {
        self.store.lock().unwrap().state.features
    }

    fn latest_clipboard(&self) -> Option<ClipboardEvent> {
        let last = self.continuity.clipboard.lock().unwrap();
        last.as_ref().map(|l| l.event.clone())
    }

    /// What a greeting carries for a device that was away.
    pub fn clipboard_for_greeting(&self, peer: &EndpointId) -> Option<Clipboard> {
        self.latest_clipboard()
            .filter(|_| self.features().clipboard && self.allows_peer(peer, |f| f.clipboard))
            .map(|event| event.item)
    }

    // Sending

    fn fan_out(self: &Arc<Self>, targets: Vec<EndpointId>, parcel: Parcel) {
        let parcel = Arc::new(parcel);
        for id in targets {
            let (this, parcel, pending) = (self.clone(), parcel.clone(), self.pending());
            tokio::spawn(async move {
                let _pending = pending;
                if let Err(e) = this.deliver(id, &parcel).await {
                    warn!(peer = %id.fmt_short(), "not delivered: {e:#}");
                }
            });
        }
    }

    async fn deliver(self: &Arc<Self>, id: EndpointId, parcel: &Parcel) -> Result<()> {
        if let Some(conn) = self.live(&id) {
            match self.request(&conn, &parcel.msg).await {
                Ok(()) => return Ok(()),
                Err(e) => debug!(peer = %id.fmt_short(), "old link failed: {e:#}"),
            }
        }
        let can_wake = {
            let store = self.store.lock().unwrap();
            store.peer(&id).ok_or(NotPaired)?.wake.is_some()
        };
        if !can_wake {
            let conn = self.link(id, false).await?;
            return self.request(&conn, &parcel.msg).await;
        }
        if let Some(body) = self.inline(&parcel.push).await {
            let topic = parcel.push.topic();
            if !self.push_body(id, &body, parcel.urgency, topic).await {
                bail!("wake-up push failed");
            }
        } else if parcel.insist {
            let conn = self.link(id, true).await?;
            self.request(&conn, &parcel.msg).await?;
        }
        // Otherwise the phone gets it with the next greeting, or not at all.
        Ok(())
    }

    /// Sends one message and waits until the peer has handled it.
    pub async fn request(&self, conn: &Connection, msg: &Msg) -> Result<()> {
        let work = async {
            let (mut send, mut recv) = conn.open_bi().await?;
            proto::write_msg(&mut send, msg).await?;
            send.finish()?;
            match proto::read_msg(&mut recv).await? {
                Msg::Ack => Ok(()),
                _ => bail!("unexpected message"),
            }
        };
        match tokio::time::timeout(REPLY_TIMEOUT, work).await {
            Ok(result) => result,
            Err(_) => {
                // A busy link may just be slow, and dropping it would interrupt
                // a file.
                if !self.is_transferring(&conn.remote_id()) {
                    self.drop_link(conn);
                }
                bail!("no answer")
            }
        }
    }

    /// The push body that carries `payload`, if it fits in one.
    async fn inline(&self, payload: &WakePayload) -> Option<Vec<u8>> {
        let mut wake = Wake {
            from: self.addr().await,
            ready: false,
            payload: Some(payload.clone()),
        };
        loop {
            let body = serde_json::to_vec(&wake).expect("payloads always serialise");
            if body.len() < MAX_INLINE {
                return Some(body);
            }
            // The start of a long message is still worth showing.
            match &mut wake.payload {
                Some(WakePayload::Notification { notification, .. })
                    if !notification.text.is_empty() =>
                {
                    let keep = notification.text.chars().count() * 3 / 4;
                    clamp(&mut notification.text, keep);
                }
                _ => return None,
            }
        }
    }

    // Receiving

    pub fn on_payload(&self, from: EndpointId, payload: WakePayload) {
        match payload {
            WakePayload::Clipboard { item, .. } => self.on_clipboard(from, item, false),
            WakePayload::Notification { notification, .. } => {
                self.on_notification(from, notification);
            }
            WakePayload::NotificationDismiss { id } => self.on_dismiss(from, id),
            WakePayload::Call { call, .. } => self.on_call(from, call),
        }
    }

    pub fn on_clipboard(&self, from: EndpointId, item: Clipboard, from_greeting: bool) {
        if !self.features().clipboard || item.origin == self.id() || !is_shareable(&item.text) {
            return;
        }
        // Name the device it was copied on, unless we do not know that one.
        let origin = self.peer_name(&item.origin).map(|name| (item.origin, name));
        let (peer, peer_name) =
            origin.unwrap_or_else(|| (from, self.peer_name(&from).unwrap_or_default()));
        let hash = hash(&item.text);
        let mut event = ClipboardEvent {
            peer,
            peer_name,
            item,
        };
        {
            let mut last = self.continuity.clipboard.lock().unwrap();
            if let Some(prev) = last.as_ref() {
                if prev.hash == hash {
                    return;
                }
                if from_greeting && event.item.timestamp_ms < prev.event.item.timestamp_ms {
                    return;
                }
                if !from_greeting {
                    // Never regress the stored timestamp on clock skew, so future greetings stay ordered.
                    event.item.timestamp_ms =
                        event.item.timestamp_ms.max(prev.event.item.timestamp_ms);
                }
            }
            *last = Some(LastClipboard {
                event: event.clone(),
                hash,
            });
        }
        info!(
            peer = %from.fmt_short(),
            bytes = event.item.text.len(),
            from_greeting,
            "clipboard received"
        );
        self.emit(Event::Clipboard(event));
    }

    pub fn on_notification(&self, from: EndpointId, notification: RemoteNotification) {
        if self.features().notifications {
            self.emit(Event::Notification(NotificationEvent {
                peer: from,
                peer_name: self.peer_name(&from).unwrap_or_default(),
                notification: notification.clamped(),
            }));
        }
    }

    pub fn on_dismiss(&self, from: EndpointId, id: String) {
        self.emit(Event::NotificationDismissed { peer: from, id });
    }

    pub fn on_call(&self, from: EndpointId, call: CallAlert) {
        if !self.features().calls {
            return;
        }
        {
            // A short call can end before the news of it arrives. Ringing
            // after that would never stop.
            let mut ended = self.continuity.ended_call.lock().unwrap();
            match call.phase {
                CallPhase::Ended => *ended = Some(call.id.clone()),
                CallPhase::Ringing | CallPhase::Talking if ended.as_ref() == Some(&call.id) => {
                    return;
                }
                CallPhase::Ringing | CallPhase::Talking => {}
            }
        }
        info!(peer = %from.fmt_short(), phase = ?call.phase, "call alert received");
        self.emit(Event::Call(CallEvent {
            peer: from,
            peer_name: self.peer_name(&from).unwrap_or_default(),
            call: call.clamped(),
        }));
    }

    fn peer_name(&self, id: &EndpointId) -> Option<String> {
        let store = self.store.lock().unwrap();
        store.peer(id).map(|p| p.name.clone())
    }

    fn peer_ids(&self) -> Vec<EndpointId> {
        let store = self.store.lock().unwrap();
        store.state.peers.iter().map(|p| p.id).collect()
    }

    fn targets_for(&self, allowed: impl Fn(Features) -> bool) -> Vec<EndpointId> {
        let store = self.store.lock().unwrap();
        store
            .state
            .peers
            .iter()
            .filter(|p| allowed(p.share) && allowed(p.accepts))
            .map(|p| p.id)
            .collect()
    }

    fn allows_peer(&self, id: &EndpointId, allowed: impl Fn(Features) -> bool) -> bool {
        let store = self.store.lock().unwrap();
        store
            .peer(id)
            .is_some_and(|p| allowed(p.share) && allowed(p.accepts))
    }

    pub fn check_paired(&self, ids: &[EndpointId]) -> Result<()> {
        let store = self.store.lock().unwrap();
        for id in ids {
            store.peer(id).context("this device is not paired")?;
        }
        Ok(())
    }
}

/// What a push carries besides waking the device. Needs no engine, so a phone
/// can show a notification without starting one.
pub fn decode_wake_payload(body: &[u8]) -> Option<WakePayload> {
    serde_json::from_slice::<Wake>(body).ok()?.payload
}

/// Who sent a push.
pub fn wake_sender(body: &[u8]) -> Option<EndpointId> {
    Some(serde_json::from_slice::<Wake>(body).ok()?.from.id)
}

fn is_shareable(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_CLIPBOARD
}

fn hash(text: &str) -> [u8; 32] {
    digest(&SHA256, text.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, DeviceKind, Network};

    #[tokio::test]
    async fn pushes_stay_small() {
        let home = tempfile::tempdir().unwrap();
        let engine = Engine::start(Config {
            data_dir: home.path().join("data"),
            download_dir: home.path().join("in"),
            default_name: "Ana".into(),
            kind: DeviceKind::Laptop,
            network: Network::Local,
            resident: true,
        })
        .await
        .unwrap();
        let copied = |len| WakePayload::Clipboard {
            from_name: "Ana".into(),
            item: Clipboard {
                id: "c1".into(),
                text: "x".repeat(len),
                timestamp_ms: 1,
                origin: engine.id(),
            },
        };
        // Half a copied text is worse than none.
        let whole = engine.inner.inline(&copied(2500)).await.unwrap();
        assert_eq!(decode_wake_payload(&whole), Some(copied(2500)));
        assert_eq!(engine.inner.inline(&copied(MAX_INLINE)).await, None);
        let target = crate::proto::WakeTarget {
            url: "https://push.example/x".into(),
            p256dh: data_encoding::BASE64URL_NOPAD.encode(&{
                use p256::elliptic_curve::sec1::ToSec1Point;
                p256::SecretKey::from_slice(&[7u8; 32])
                    .unwrap()
                    .public_key()
                    .to_sec1_point(false)
                    .as_bytes()
                    .to_vec()
            }),
            auth: data_encoding::BASE64URL_NOPAD.encode(&[9u8; 16]),
            vapid_pkcs8: crate::wake::generate_vapid().unwrap(),
        };
        assert!(crate::wake::encrypt_for_test(&target, &whole).is_ok());

        let long = WakePayload::Notification {
            from_name: "Ana".into(),
            notification: RemoteNotification {
                id: "n1".into(),
                app: "Chat".into(),
                title: "Dana".into(),
                text: "語".repeat(1000),
                timestamp_ms: 1,
            },
        };
        let body = engine.inner.inline(&long).await.unwrap();
        assert!(body.len() < MAX_INLINE);
        let Some(WakePayload::Notification { notification, .. }) = decode_wake_payload(&body)
        else {
            panic!("not a notification");
        };
        assert!(notification.text.chars().count() > 300);
        engine.shutdown().await;
    }
}
