//! Clipboard, notifications and calls. Unlike a transfer, none of these is
//! worth a queue: each device gets one attempt, over whatever costs it least.

use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use iroh::{
    EndpointId,
    endpoint::{Connection, RecvStream, SendStream},
};
use ring::digest::{SHA256, digest};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::{
    ActionEvent, CallEvent, ClipboardEvent, ClipboardImageEvent, Engine, Event, NotificationApps,
    NotificationEvent, RingEvent,
    engine::{Inner, NotPaired, REPLY_TIMEOUT, new_id},
    proto::{
        self, CallAlert, CallPhase, Clipboard, ClipboardImage, Data, Features, Msg,
        NotificationAction, RemoteNotification, Wake, WakePayload, clamp, content,
    },
    ringing::is_current,
    store::write_private,
    transfer::reply,
    wake::{MAX_PLAINTEXT, PushResult, Urgency},
};

const MAX_CLIPBOARD: usize = 256 * 1024;
/// Copying a large photo should not fill a mobile data plan by itself.
const MAX_IMAGE: usize = 16 * 1024 * 1024;
/// When the user asked for it. Devices hold the whole image in memory.
pub const MAX_CLIPBOARD_IMAGE: usize = 64 * 1024 * 1024;
/// An image that takes longer would replace what the user copied since.
pub(crate) const BODY_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(crate) struct Continuity {
    clipboard: Mutex<LastClipboard>,
    /// Two images at once would remove each other's file.
    saving_image: Mutex<()>,
    ended_call: Mutex<Option<String>>,
    /// Held while a button of ours is pressed for another device.
    acting: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct LastClipboard {
    /// What greetings offer. An image is not kept for them.
    text: Option<LastText>,
    /// Setting the system clipboard reports it as a new copy. Recognising the
    /// content is what keeps two devices from sending it back and forth.
    hash: Option<[u8; 32]>,
    timestamp_ms: u64,
    /// Where it was copied, and when by the clock there.
    origin: Option<(EndpointId, u64)>,
    /// When this arrived or was copied here.
    at: Option<Instant>,
}

struct LastText {
    event: ClipboardEvent,
    recipients: Option<Vec<EndpointId>>,
    sending: Vec<EndpointId>,
}

// A live copy can open the very link that triggers catch-up. Suppress its
// replay for that peer until delivery finishes, fails or is cancelled.
struct SendingCopy<'a> {
    clipboard: &'a Mutex<LastClipboard>,
    peer: EndpointId,
    id: &'a str,
}

impl Drop for SendingCopy<'_> {
    fn drop(&mut self) {
        if let Some(last) = &mut self.clipboard.lock().unwrap().text
            && last.event.item.id == self.id
        {
            last.sending.retain(|p| *p != self.peer);
        }
    }
}

impl LastClipboard {
    /// Notes something copied here and returns its time, or None if it only
    /// is what another device had copied.
    fn copied(&mut self, by: EndpointId, hash: [u8; 32], explicit: bool) -> Option<u64> {
        if !explicit && self.hash == Some(hash) {
            return None;
        }
        self.hash = Some(hash);
        // Later than what it replaces, even if another clock is ahead.
        self.timestamp_ms = now_ms().max(self.timestamp_ms.saturating_add(1));
        self.origin = Some((by, self.timestamp_ms));
        self.at = Some(Instant::now());
        Some(self.timestamp_ms)
    }

    /// Whether something newer took the place of an image from `origin`
    /// while that was on its way since `started`.
    fn overtook(&self, origin: (EndpointId, u64), started: Instant) -> bool {
        // The address of a picture is often copied along with it, and only
        // arrives sooner.
        let before = |(id, sent)| id == origin.0 && sent < origin.1;
        self.at.is_some_and(|at| at > started) && !self.origin.is_some_and(before)
    }
}

/// The peer answered that it does not take this.
#[derive(Debug)]
pub struct Refused {
    /// Machine-readable refusal, when supplied. For example, `busy` or `not_taken`.
    pub code: Option<String>,
    pub reason: String,
}

impl Refused {
    fn not_taken(reason: String) -> Self {
        Self {
            code: Some(proto::CODE_NOT_TAKEN.into()),
            reason,
        }
    }
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}
impl std::error::Error for Refused {}

/// Who gets a copy, what they get, and its size.
type Copied = (Vec<EndpointId>, Parcel, usize);

/// The same news in both forms it can travel in.
pub(crate) struct Parcel {
    pub msg: Msg,
    pub image: Option<(u64, Bytes)>,
    /// None if it never fits in one.
    pub push: Option<WakePayload>,
    pub urgency: Urgency,
    /// Worth waking a phone and connecting to it if a push cannot hold it.
    pub insist: bool,
}

impl Engine {
    pub fn features(&self) -> Features {
        self.inner.features()
    }

    pub fn set_features(&self, features: Features) {
        let changed = self.inner.change_receives(|| {
            let mut store = self.inner.store.lock().unwrap();
            if store.state.features == features {
                return false;
            }
            store.state.features = features;
            store.save_logged();
            true
        });
        if changed {
            self.inner.emit(Event::FeaturesChanged(features));
        }
    }

    /// Update the receive list atomically. Peers that are away learn about
    /// the change on their next connection.
    pub fn set_receivable(&self, names: &[&str], on: bool) -> Result<()> {
        self.inner.change_receives(|| {
            let mut list = self.inner.receivable.lock().unwrap();
            let mut updated = list.clone();
            for &name in names {
                if !content::is_name(name) {
                    bail!("Invalid capability name");
                }
                if on {
                    updated.insert(name.to_owned());
                } else {
                    updated.remove(name);
                }
            }
            if updated.len() > content::MAX_NAMES {
                bail!("Too many capabilities");
            }
            *list = updated;
            Ok(())
        })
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
        self.send_copy(self.prepare_clipboard(text, targets, explicit)?);
        Ok(())
    }

    /// Like [`Engine::set_clipboard`], for a PNG or JPEG image.
    pub fn set_clipboard_image(
        &self,
        image: Vec<u8>,
        targets: Option<Vec<EndpointId>>,
        explicit: bool,
    ) -> Result<()> {
        self.send_copy(self.prepare_image(image, targets, explicit)?);
        Ok(())
    }

    fn send_copy(&self, copy: Option<Copied>) {
        let Some((targets, parcel, bytes)) = copy else {
            return;
        };
        let explicit = parcel.insist;
        let target_count = targets.len();
        self.inner.fan_out(targets, parcel);
        info!(targets = target_count, bytes, explicit, "clipboard sent");
    }

    /// Shares copied text and waits for each peer's delivery result, returning
    /// how many peers received it.
    pub async fn send_clipboard_now(
        &self,
        text: String,
        targets: Option<Vec<EndpointId>>,
        explicit: bool,
    ) -> Result<usize> {
        let copy = self.prepare_clipboard(text, targets, explicit)?;
        Ok(self.deliver_copy(copy).await)
    }

    /// Like [`Engine::send_clipboard_now`], for a PNG or JPEG image.
    pub async fn send_clipboard_image_now(
        &self,
        image: Vec<u8>,
        targets: Option<Vec<EndpointId>>,
        explicit: bool,
    ) -> Result<usize> {
        let copy = self.prepare_image(image, targets, explicit)?;
        Ok(self.deliver_copy(copy).await)
    }

    async fn deliver_copy(&self, copy: Option<Copied>) -> usize {
        let Some((targets, parcel, bytes)) = copy else {
            return 0;
        };
        let explicit = parcel.insist;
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
        delivered
    }

    fn prepare_clipboard(
        &self,
        text: String,
        targets: Option<Vec<EndpointId>>,
        explicit: bool,
    ) -> Result<Option<Copied>> {
        if !is_shareable(&text) || (!explicit && !self.features().clipboard) {
            return Ok(None);
        }
        let recipients = targets.clone();
        let targets = match targets {
            Some(ids) => {
                self.inner.check_takes(&ids, content::CLIPBOARD)?;
                ids
            }
            None => self.inner.targets_for(content::CLIPBOARD, explicit),
        };
        if targets.is_empty() && !explicit {
            return Ok(None);
        }
        let from_name = self.name();
        let item = {
            let mut last = self.inner.continuity.clipboard.lock().unwrap();
            let Some(timestamp_ms) = last.copied(self.id(), hash(text.as_bytes()), explicit) else {
                return Ok(None);
            };
            let item = Clipboard {
                id: new_id(),
                text,
                timestamp_ms,
                origin: self.id(),
            };
            last.text = Some(LastText {
                recipients,
                sending: vec![],
                event: ClipboardEvent {
                    peer: self.id(),
                    peer_name: from_name.clone(),
                    item: item.clone(),
                    from_greeting: false,
                },
            });
            item
        };
        let bytes = item.text.len();
        Ok(Some((
            targets,
            Parcel {
                image: None,
                msg: Msg::Data(Data::json_with_id(
                    content::CLIPBOARD,
                    item.id.clone(),
                    &item,
                )),
                push: Some(WakePayload::Clipboard { from_name, item }),
                urgency: Urgency::High,
                insist: explicit,
            },
            bytes,
        )))
    }

    fn prepare_image(
        &self,
        image: Vec<u8>,
        targets: Option<Vec<EndpointId>>,
        explicit: bool,
    ) -> Result<Option<Copied>> {
        if !explicit && (image.len() > MAX_IMAGE || !self.features().clipboard) {
            return Ok(None);
        }
        let Some(mime) = image_type(&image) else {
            bail!("only PNG and JPEG images can be copied to other devices");
        };
        if image.len() > MAX_CLIPBOARD_IMAGE {
            bail!("This image is too large for the clipboard. Send it as a file.");
        }
        let targets = match targets {
            Some(ids) => {
                self.inner.check_takes(&ids, content::CLIPBOARD_IMAGE)?;
                ids
            }
            None => self.inner.targets_for(content::CLIPBOARD_IMAGE, explicit),
        };
        if targets.is_empty() {
            if explicit {
                bail!("None of your devices can receive copied images right now");
            }
            return Ok(None);
        }
        let hash = hash(&image);
        let mut last = self.inner.continuity.clipboard.lock().unwrap();
        let Some(timestamp_ms) = last.copied(self.id(), hash, explicit) else {
            return Ok(None);
        };
        let bytes = image.len();
        Ok(Some((
            targets,
            Parcel {
                image: Some((timestamp_ms, image.into())),
                msg: {
                    let image = ClipboardImage {
                        mime: mime.into(),
                        size: bytes as u64,
                        timestamp_ms,
                    };
                    let mut data = Data::stream(
                        content::CLIPBOARD_IMAGE,
                        crate::engine::new_id(),
                        image.size,
                    );
                    data.metadata = serde_json::to_value(image)?;
                    Msg::Data(data)
                },
                push: None,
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
        self.push_notification_to(notification, None)
    }

    /// A sender's app selection can only narrow the devices already opted in.
    pub fn push_notification_to(
        &self,
        notification: RemoteNotification,
        devices: Option<&[EndpointId]>,
    ) {
        if !self.features().notifications {
            return;
        }
        let mut targets = self.inner.targets_for(content::NOTIFICATION, false);
        if let Some(ids) = devices {
            targets.retain(|id| ids.contains(id));
        }
        if targets.is_empty() {
            return;
        }
        let notification = notification.clamped();
        self.inner.fan_out(
            targets,
            Parcel {
                image: None,
                msg: Msg::data(content::NOTIFICATION, &notification),
                push: Some(WakePayload::Notification {
                    from_name: self.name(),
                    notification,
                }),
                urgency: Urgency::Normal,
                insist: false,
            },
        );
    }

    pub fn notification_apps(&self, id: EndpointId) -> Result<NotificationApps> {
        let store = self.inner.store.lock().unwrap();
        Ok(store.peer(&id).ok_or(NotPaired)?.notification_apps.clone())
    }

    /// With no app selected this changes every app, including future ones.
    pub fn set_notification_app(
        &self,
        id: EndpointId,
        app: Option<&str>,
        enabled: bool,
    ) -> Result<()> {
        let mut store = self.inner.store.lock().unwrap();
        let filter = &mut store.peer_mut(&id).ok_or(NotPaired)?.notification_apps;
        if let Some(app) = app {
            if app.is_empty() || app.len() > 1024 || app.chars().any(char::is_control) {
                bail!("Invalid app identifier");
            }
            filter
                .apps
                .entry(app.to_owned())
                .or_insert_with(|| (app.to_owned(), enabled))
                .1 = enabled;
        } else {
            filter.block_new = !enabled;
            for (_, allowed) in filter.apps.values_mut() {
                *allowed = enabled;
            }
        }
        store.save()
    }

    /// Tells `peer` that its notification was dismissed here.
    pub fn dismiss_notification(&self, peer: EndpointId, id: String) {
        if self
            .inner
            .check_takes(&[peer], content::NOTIFICATION_DISMISS)
            .is_err()
        {
            return;
        }
        self.inner.fan_out(
            vec![peer],
            Parcel {
                image: None,
                msg: Msg::data(content::NOTIFICATION_DISMISS, &id),
                push: Some(WakePayload::NotificationDismiss { id }),
                urgency: Urgency::Normal,
                insist: false,
            },
        );
    }

    /// Presses a button of a notification on `peer`, waking it if necessary,
    /// and waits until that is done. The error says whether a reply went out.
    /// Trying again with the same `action` never sends it twice.
    pub async fn act_on_notification(
        &self,
        peer: EndpointId,
        action: NotificationAction,
    ) -> Result<()> {
        self.inner
            .check_takes(&[peer], content::NOTIFICATION_ACTION)?;
        let name = self.inner.peer_name(&peer).ok_or(NotPaired)?;
        let _pending = self.inner.pending();
        // Someone waits for this, so earlier unanswered wake-ups don't count.
        self.inner.wakes.lock().unwrap().remove(&peer);
        // Only the wake-up is pushed. A pushed reply could arrive hours later,
        // when it has long been given up here, and nobody would hear of it.
        let sending = action.text.is_some();
        let msg = Msg::data(content::NOTIFICATION_ACTION, &action);
        let mut asked = false;
        for _ in 0..2 {
            let Ok(conn) = self.inner.link(peer, true).await else {
                break;
            };
            match self.inner.request(&conn, &msg).await {
                Ok(()) => return Ok(()),
                Err(e) if e.is::<Refused>() && sending => bail!("Not sent. {e}"),
                Err(e) if e.is::<Refused>() => return Err(e),
                Err(e) => {
                    debug!(peer = %peer.fmt_short(), "no answer to a button: {e:#}");
                    asked = true;
                    if !self.inner.is_transferring(&peer) {
                        self.inner.drop_link(&conn);
                    }
                }
            }
        }
        match (asked, sending) {
            (true, true) => {
                bail!("{name} didn’t answer. If you try again, it is still sent only once.")
            }
            (true, false) => bail!("{name} didn’t answer."),
            (false, true) => bail!("Not sent. {name} can’t be reached."),
            (false, false) => bail!("{name} can’t be reached."),
        }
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
        let mut targets = self.inner.targets_for(content::CALL, false);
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
                image: None,
                msg: Msg::data(content::CALL, &call),
                push: Some(WakePayload::Call {
                    from_name: self.name(),
                    call,
                }),
                urgency: Urgency::High,
                insist: false,
            },
        );
        info!(targets = target_count, ?phase, "call alert sent");
    }
}

impl Inner {
    pub fn features(&self) -> Features {
        self.store.lock().unwrap().state.features
    }

    /// What this device takes right now.
    pub fn receives(&self) -> BTreeSet<String> {
        let store = self.store.lock().unwrap();
        let mut list = self.receivable.lock().unwrap().clone();
        list.retain(|content| store.state.features.allow(content));
        list
    }

    /// Whether this device takes `content` right now.
    pub fn takes(&self, content: &str) -> bool {
        let store = self.store.lock().unwrap();
        store.state.features.allow(content) && self.receivable.lock().unwrap().contains(content)
    }

    /// Everything gets an answer. Silence looks like a broken link, and the
    /// sender would try again.
    pub fn refuses(&self, msg: &Msg) -> bool {
        msg.content().is_some_and(|content| !self.takes(content))
    }

    fn latest_clipboard(&self) -> Option<ClipboardEvent> {
        let last = self.continuity.clipboard.lock().unwrap();
        last.text.as_ref().map(|l| l.event.clone())
    }

    /// What to replay after a device reconnects.
    pub fn clipboard_for_greeting(&self, peer: &EndpointId) -> Option<Clipboard> {
        let takes_images = {
            let store = self.store.lock().unwrap();
            let record = store.peer(peer)?;
            if !store.state.features.clipboard
                || !record.share.clipboard
                || !record.takes(content::CLIPBOARD)
            {
                return None;
            }
            record.takes(content::CLIPBOARD_IMAGE)
        };
        // Only the origin knows which devices were selected for this copy.
        let last = self.continuity.clipboard.lock().unwrap();
        let newest = last.timestamp_ms;
        let last = last.text.as_ref()?;
        // Replaying older text would replace a more recent image.
        if takes_images && last.event.item.timestamp_ms < newest {
            return None;
        }
        (last.event.item.origin == self.id()
            && !last.sending.contains(peer)
            && last
                .recipients
                .as_ref()
                .is_none_or(|ids| ids.contains(peer)))
        .then(|| last.event.item.clone())
    }

    /// Wait for a fresh declaration before replaying a copy.
    pub fn catch_up_clipboard(self: &Arc<Self>, conn: &Connection) {
        let Some(item) = self.clipboard_for_greeting(&conn.remote_id()) else {
            return;
        };
        let mut data = Data::json_with_id(content::CLIPBOARD, item.id.clone(), &item);
        data.replay = true;
        let (this, conn) = (self.clone(), conn.clone());
        tokio::spawn(async move {
            let _ = this.request(&conn, &Msg::Data(data)).await;
        });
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

    pub async fn deliver(self: &Arc<Self>, id: EndpointId, parcel: &Parcel) -> Result<()> {
        let _copy = if let Some(WakePayload::Clipboard { item, .. }) = &parcel.push
            && let Some(last) = &mut self.continuity.clipboard.lock().unwrap().text
            && last.event.item.id == item.id
        {
            last.sending.push(id);
            Some(SendingCopy {
                clipboard: &self.continuity.clipboard,
                peer: id,
                id: &item.id,
            })
        } else {
            None
        };
        let can_wake = {
            let store = self.store.lock().unwrap();
            store.peer(&id).ok_or(NotPaired)?.wake.is_some()
        };
        let conn = match self.live(&id) {
            Some(conn) => Some(conn),
            None if can_wake => None,
            None => Some(self.link(id, false).await?),
        };
        if let Some(conn) = conn {
            match self
                .request_with_body(
                    &conn,
                    &parcel.msg,
                    parcel.image.as_ref().map(|(_, b)| b.as_ref()),
                )
                .await
            {
                Ok(()) => return Ok(()),
                Err(e) if e.is::<Refused>() => return Err(e),
                Err(e) => {
                    if crate::engine::is_not_paired(&conn) {
                        return Err(NotPaired.into());
                    }
                    // Don't interrupt a file just because a control stream failed.
                    if conn.close_reason().is_none() && self.is_transferring(&id) {
                        return Err(e);
                    }
                    debug!(peer = %id.fmt_short(), "link failed: {e:#}");
                    self.drop_link(&conn);
                }
            }
        }
        let mut wake = false;
        if can_wake
            && let Some(push) = &parcel.push
            && let Some(body) = self.inline(push).await
            && self.can_push(id, push)
        {
            let topic = push.topic();
            if self.push_body(id, &body, parcel.urgency, topic).await == Some(PushResult::Sent) {
                return Ok(());
            }
        } else if can_wake {
            wake = parcel.insist
                || self
                    .store
                    .lock()
                    .unwrap()
                    .peer(&id)
                    .and_then(|peer| peer.wake.as_ref())
                    .is_some_and(|target| !target.inline);
        }
        // Push may be down on a working LAN. A large automatic copy also
        // needs a real connection before we can count it as delivered.
        let fresh = self.link(id, wake).await?;
        if let Some((timestamp, _)) = &parcel.image
            && !parcel.insist
            && *timestamp < self.continuity.clipboard.lock().unwrap().timestamp_ms
        {
            bail!("something newer was copied");
        }
        self.request_with_body(
            &fresh,
            &parcel.msg,
            parcel.image.as_ref().map(|(_, b)| b.as_ref()),
        )
        .await
    }

    /// Stream credit can take time. Recheck after it arrives.
    pub(crate) async fn open_request(
        &self,
        conn: &Connection,
        msg: &Msg,
    ) -> Result<(SendStream, RecvStream)> {
        let (mut send, recv) = conn.open_bi().await?;
        if let Some(name) = msg.content() {
            self.check_takes(&[conn.remote_id()], name)?;
        }
        proto::write_msg(&mut send, msg).await?;
        Ok((send, recv))
    }

    /// Sends one message and waits until the peer has handled it.
    pub async fn request(&self, conn: &Connection, msg: &Msg) -> Result<()> {
        self.request_with_body(conn, msg, None).await
    }

    pub(crate) async fn request_with_body(
        &self,
        conn: &Connection,
        msg: &Msg,
        body: Option<&[u8]>,
    ) -> Result<()> {
        let body = body.or_else(|| match msg {
            Msg::Data(data) if data.waits_for_accept() => Some(data.body.as_slice()),
            _ => None,
        });
        let work = async {
            let (mut send, mut recv) = self.open_request(conn, msg).await?;
            if body.is_none() {
                send.finish()?;
            }
            let answer = proto::read_msg(&mut recv).await?;
            anyhow::Ok((send, recv, answer))
        };
        let answer = match tokio::time::timeout(REPLY_TIMEOUT, work).await {
            Ok(result) => match (result?, body) {
                ((mut send, mut recv, Msg::Accept { offsets }), Some(bytes)) => {
                    let [offset] = offsets.as_slice() else {
                        bail!("invalid stream offsets")
                    };
                    let bytes = bytes
                        .get(usize::try_from(*offset)?..)
                        .context("invalid offset")?;
                    let sent = async {
                        send.write_all(bytes).await?;
                        send.finish()?;
                        proto::read_msg(&mut recv).await
                    };
                    // Too late to be of use, so not worth another attempt.
                    let late = || Refused {
                        reason: "the connection is too slow".into(),
                        code: None,
                    };
                    tokio::time::timeout(BODY_TIMEOUT, sent)
                        .await
                        .map_err(|_| late())??
                }
                ((_, _, answer), _) => answer,
            },
            Err(_) => {
                // A busy link may just be slow, and dropping it would interrupt
                // a file.
                if !self.is_transferring(&conn.remote_id()) {
                    self.drop_link(conn);
                }
                bail!("no answer")
            }
        };
        match answer {
            Msg::Ack | Msg::Done => Ok(()),
            Msg::Reject { reason, code } => Err(Refused { reason, code }.into()),
            _ => bail!("unexpected message"),
        }
    }

    pub fn can_push(&self, id: EndpointId, payload: &WakePayload) -> bool {
        let store = self.store.lock().unwrap();
        store.peer(&id).is_some_and(|peer| {
            peer.wake.as_ref().is_some_and(|wake| wake.inline)
                && payload.content().is_some_and(|name| peer.takes(name))
        })
    }

    /// The push body that carries `payload`, if it fits in one.
    pub async fn inline(&self, payload: &WakePayload) -> Option<Vec<u8>> {
        let mut wake = Wake {
            from: self.addr().await,
            ready: false,
            payload: Some(payload.clone()),
        };
        loop {
            let body = serde_json::to_vec(&wake).expect("payloads always serialise");
            if body.len() <= MAX_PLAINTEXT {
                return Some(body);
            }
            // The start of a long message is still worth showing.
            match &mut wake.payload {
                Some(WakePayload::Notification { notification, .. })
                    if !notification.buttons.is_empty() =>
                {
                    notification.buttons.pop();
                }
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
        if payload
            .content()
            .is_some_and(|c| self.inbox_names.contains(c) || !self.takes(c))
        {
            debug!(peer = %from.fmt_short(), "ignored a push that we do not take");
            return;
        }
        match payload {
            WakePayload::Clipboard { item, .. } => self.on_clipboard(from, item, false),
            WakePayload::Notification { notification, .. } => {
                self.on_notification(from, notification);
            }
            WakePayload::NotificationDismiss { id } => self.on_dismiss(from, id),
            WakePayload::Call { call, .. } => self.on_call(from, call),
            WakePayload::Ring {
                id,
                on,
                timestamp_ms,
                ..
            } => {
                if is_current(on, timestamp_ms) {
                    self.on_ring(from, id, on);
                }
            }
            WakePayload::Unknown => {}
        }
    }

    pub fn on_clipboard(&self, from: EndpointId, item: Clipboard, from_greeting: bool) {
        if !self.takes(content::CLIPBOARD) || item.origin == self.id() || !is_shareable(&item.text)
        {
            return;
        }
        // Name the device it was copied on, unless we do not know that one.
        let origin = self.peer_name(&item.origin).map(|name| (item.origin, name));
        let (peer, peer_name) =
            origin.unwrap_or_else(|| (from, self.peer_name(&from).unwrap_or_default()));
        let hash = hash(item.text.as_bytes());
        let sent = (item.origin, item.timestamp_ms);
        let mut event = ClipboardEvent {
            peer,
            peer_name,
            item,
            from_greeting,
        };
        {
            let mut last = self.continuity.clipboard.lock().unwrap();
            if last.hash == Some(hash) {
                return;
            }
            if from_greeting && event.item.timestamp_ms < last.timestamp_ms {
                return;
            }
            // Never regress the stored timestamp on clock skew, so future greetings stay ordered.
            event.item.timestamp_ms = event.item.timestamp_ms.max(last.timestamp_ms);
            *last = LastClipboard {
                hash: Some(hash),
                timestamp_ms: event.item.timestamp_ms,
                origin: Some(sent),
                at: Some(Instant::now()),
                text: Some(LastText {
                    event: event.clone(),
                    recipients: None,
                    sending: vec![],
                }),
            };
            self.discard_images(None);
        }
        info!(
            peer = %from.fmt_short(),
            bytes = event.item.text.len(),
            from_greeting,
            "clipboard received"
        );
        self.emit(Event::Clipboard(event));
    }

    pub async fn receive_image(
        self: &Arc<Self>,
        from: EndpointId,
        mut send: SendStream,
        mut recv: RecvStream,
        image: ClipboardImage,
        data: &Data,
    ) -> Result<()> {
        // A phone may otherwise stop the engine in between.
        let _pending = self.pending();
        let started = Instant::now();
        if image.size == 0 || extension(&image.mime).is_none() {
            return refuse(&mut send).await;
        }
        let Some(bytes) = self
            .read_object(from, data, MAX_CLIPBOARD_IMAGE as u64, &mut send, &mut recv)
            .await?
        else {
            return refuse(&mut send).await;
        };
        let this = self.clone();
        let saved = tokio::task::spawn_blocking(move || {
            this.on_image(from, bytes, image.timestamp_ms, started)
        });
        if let Err(e) = saved.await? {
            return reply(&mut send, &Msg::reject(format!("{e:#}"))).await;
        }
        reply(&mut send, &Msg::Ack).await
    }

    fn on_image(
        &self,
        from: EndpointId,
        bytes: Vec<u8>,
        timestamp_ms: u64,
        started: Instant,
    ) -> Result<()> {
        // Every client gives this to an image decoder or another app.
        let _saving = self.continuity.saving_image.lock().unwrap();
        let mime = image_type(&bytes).context("this is not a PNG or JPEG image")?;
        let hash = hash(&bytes);
        let stamp = timestamp_ms.max(
            self.continuity
                .clipboard
                .lock()
                .unwrap()
                .timestamp_ms
                .saturating_add(1),
        );
        let name = format!(
            "{stamp}-{}.{}",
            new_id(),
            extension(mime).expect("a type we know")
        );
        let path = self.images_dir().join(name);
        std::fs::create_dir_all(self.images_dir())?;
        write_private(&path, &bytes)?;
        {
            let mut last = self.continuity.clipboard.lock().unwrap();
            if last.hash == Some(hash) || last.overtook((from, timestamp_ms), started) {
                let _ = std::fs::remove_file(&path);
                return Ok(());
            }
            last.hash = Some(hash);
            last.timestamp_ms = stamp.max(last.timestamp_ms.saturating_add(1));
            last.origin = Some((from, timestamp_ms));
            last.at = Some(started);
            self.discard_images(Some(&path));
        }
        info!(peer = %from.fmt_short(), bytes = bytes.len(), mime, "clipboard image received");
        self.emit(Event::ClipboardImage(ClipboardImageEvent {
            peer: from,
            peer_name: self.peer_name(&from).unwrap_or_default(),
            path,
            mime,
        }));
        Ok(())
    }

    pub fn images_dir(&self) -> PathBuf {
        self.config.data_dir.join("clipboard")
    }

    /// The phone's clipboard may still hold the last image. After a restart
    /// older text must not replace it either.
    pub fn remember_image(&self) {
        let stamp = std::fs::read_dir(self.images_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let stamped = name
                    .to_str()
                    .and_then(|s| s.split_once('-'))
                    .and_then(|(ms, _)| ms.parse::<u64>().ok());
                stamped.or_else(|| entry.metadata().ok()?.modified().ok().map(unix_ms))
            })
            .max();
        if let Some(stamp) = stamp {
            self.continuity.clipboard.lock().unwrap().timestamp_ms = stamp;
        }
    }

    /// Android's clipboard only refers to the file of the last image, so that
    /// one stays until something else arrives.
    pub fn discard_images(&self, except: Option<&Path>) {
        for entry in std::fs::read_dir(self.images_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            if Some(entry.path().as_path()) != except {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    pub fn on_notification(&self, from: EndpointId, notification: RemoteNotification) {
        let mut notification = notification.clamped();
        let mut store = self.store.lock().unwrap();
        let Some(peer) = store.peer_mut(&from) else {
            return;
        };
        if !peer.takes(content::NOTIFICATION_ACTION) {
            notification.buttons.clear();
        }
        let peer_name = peer.name.clone();
        let filter = &mut peer.notification_apps;
        let key = &notification.app_id;
        let known = filter.apps.get(key);
        let allowed = known.map_or(!filter.block_new, |(_, enabled)| *enabled);
        // Phones also receive inline pushes without an engine. They keep the
        // same app list in Android preferences for both delivery paths.
        if self.config.resident && !key.is_empty() && (known.is_some() || filter.apps.len() < 4096)
        {
            let label = crate::store::clean_name(&notification.app);
            if known.is_none_or(|(name, _)| name != &label) {
                filter.apps.insert(key.clone(), (label, allowed));
                store.save_logged();
            }
        }
        drop(store);
        if allowed {
            self.emit(Event::Notification(NotificationEvent {
                peer: from,
                peer_name,
                notification,
            }));
        }
    }

    pub fn on_dismiss(&self, from: EndpointId, id: String) {
        self.emit(Event::NotificationDismissed { peer: from, id });
    }

    /// Has the client press one of our buttons, once for each id.
    pub async fn on_action(
        &self,
        from: EndpointId,
        action: NotificationAction,
    ) -> Result<(), String> {
        if action.id.is_empty() || action.id.len() > 64 {
            return Err("This notification button is invalid.".into());
        }
        let key = format!("action-{}-{}", from.fmt_short(), action.id);
        // It can come again over a new connection while we are still at it.
        let _acting = self.continuity.acting.lock().await;
        {
            let store = self.store.lock().unwrap();
            if store
                .completed(content::NOTIFICATION_ACTION)
                .any(|id| id == &key)
            {
                return Ok(());
            }
            let shared = |p: &crate::store::PeerRecord| p.share.allow(content::NOTIFICATION);
            if !store.peer(&from).is_some_and(shared) {
                return Err("Notifications are no longer shared.".into());
            }
        }
        let (done, mut outcome) = mpsc::channel(1);
        self.emit(Event::NotificationAction(ActionEvent {
            peer: from,
            action,
            done,
        }));
        let refused = || Err("The device can’t do this.".into());
        outcome.recv().await.unwrap_or_else(refused)?;
        info!(peer = %from.fmt_short(), "notification button pressed");
        let mut store = self.store.lock().unwrap();
        store.complete(content::NOTIFICATION_ACTION, &key);
        store.save_logged();
        Ok(())
    }

    pub fn on_call(&self, from: EndpointId, call: CallAlert) {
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

    pub fn peer_name(&self, id: &EndpointId) -> Option<String> {
        let store = self.store.lock().unwrap();
        store.peer(id).map(|p| p.name.clone())
    }

    /// Peers to send `content` to. `explicit` ones were asked for by the user,
    /// whatever is shared automatically.
    pub fn targets_for(&self, content: &str, explicit: bool) -> Vec<EndpointId> {
        let store = self.store.lock().unwrap();
        store
            .state
            .peers
            .iter()
            .filter(|p| (explicit || p.share.allow(content)) && p.takes(content))
            .map(|p| p.id)
            .collect()
    }

    /// An explicit delivery can be the first contact since a peer added a
    /// capability. The sender checks the fresh greeting before writing.
    pub(crate) fn check_data_target(&self, id: EndpointId, content: &str) -> Result<String> {
        if !content::is_name(content) {
            bail!("Invalid capability name");
        }
        if self.live(&id).is_some() {
            self.check_takes(&[id], content)?;
        }
        self.peer_name(&id).context("this device is not paired")
    }

    pub fn check_takes(&self, ids: &[EndpointId], content: &str) -> Result<()> {
        let store = self.store.lock().unwrap();
        for id in ids {
            let peer = store.peer(id).context("this device is not paired")?;
            if !peer.takes(content) {
                if content == content::RING {
                    bail!(Refused::not_taken(format!(
                        "{} can’t ring right now",
                        peer.name
                    )));
                }
                let what = match content {
                    content::FILE => "files",
                    content::TEXT => "text",
                    content::CLIPBOARD => "copied text",
                    content::NOTIFICATION_ACTION => "replies to notifications",
                    content::CLIPBOARD_IMAGE => "copied images",
                    _ => "this",
                };
                bail!(Refused::not_taken(format!(
                    "{} doesn’t accept {what} right now",
                    peer.name
                )));
            }
        }
        Ok(())
    }
}

pub(crate) async fn refuse(send: &mut SendStream) -> Result<()> {
    reply(send, &Msg::not_taken()).await
}

/// Delivers a small push through the same event API as a running engine.
/// Returns false only when there was no inline payload. A blocked event is
/// consumed so it cannot start a service or bypass the receiver's settings.
///
/// `receives` is what the client started with, as in [`crate::Config`].
pub fn dispatch_inline(
    body: &[u8],
    receives: &[String],
    features: Features,
    paired: impl FnOnce(EndpointId) -> bool,
    deliver: impl FnOnce(Event),
) -> bool {
    let Ok(Wake {
        from,
        payload: Some(payload),
        ..
    }) = serde_json::from_slice(body)
    else {
        return false;
    };
    let peer = from.id;
    let takes = |c: &str| features.allow(c) && receives.iter().any(|name| name == c);
    if !paired(peer) || payload.content().is_some_and(|c| !takes(c)) {
        return true;
    }
    let event = match payload {
        WakePayload::Clipboard { from_name, item } => {
            if !is_shareable(&item.text) {
                return true;
            }
            Event::Clipboard(ClipboardEvent {
                peer,
                peer_name: from_name,
                item,
                from_greeting: false,
            })
        }
        WakePayload::Notification {
            from_name,
            notification,
        } => Event::Notification(NotificationEvent {
            peer,
            peer_name: from_name,
            notification: notification.clamped(),
        }),
        WakePayload::NotificationDismiss { id } => Event::NotificationDismissed { peer, id },
        WakePayload::Unknown => return true,
        WakePayload::Call { from_name, call } => Event::Call(CallEvent {
            peer,
            peer_name: from_name,
            call: call.clamped(),
        }),
        WakePayload::Ring {
            on, timestamp_ms, ..
        } if !is_current(on, timestamp_ms) => return true,
        WakePayload::Ring {
            from_name, id, on, ..
        } => Event::Ring(RingEvent {
            peer,
            peer_name: from_name,
            id,
            on,
        }),
    };
    deliver(event);
    true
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

/// The two types that every platform can show and paste. The content decides:
/// what a clipboard claims about it can be wrong.
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else {
        None
    }
}

fn extension(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        _ => None,
    }
}

/// Reads an image to copy, but no more of it than the engine would take.
pub fn read_clipboard_image(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_CLIPBOARD_IMAGE as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

pub(crate) fn now_ms() -> u64 {
    unix_ms(SystemTime::now())
}

fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, DeviceKind, Network, NotificationButton, proto::MAX_BUTTONS};

    #[tokio::test]
    async fn pushes_stay_small() {
        let home = tempfile::tempdir().unwrap();
        let engine = Engine::start(Config {
            data_dir: home.path().join("data"),
            download_dir: home.path().join("in"),
            default_name: "Ana".into(),
            kind: DeviceKind::Laptop,
            receives: ["file", "text", "clipboard", "notification", "call"]
                .map(Into::into)
                .into(),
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
        assert_eq!(engine.inner.inline(&copied(MAX_PLAINTEXT)).await, None);
        let target = crate::wake::target_for_test("https://push.example/x".into());
        assert!(crate::wake::encrypt_for_test(&target, &whole).is_ok());
        let largest = crate::wake::encrypt_for_test(&target, &[0; MAX_PLAINTEXT]).unwrap();
        assert_eq!(largest.len(), 4096);
        assert!(crate::wake::encrypt_for_test(&target, &[0; MAX_PLAINTEXT + 1]).is_err());

        let long = WakePayload::Notification {
            from_name: "Ana".into(),
            notification: RemoteNotification {
                id: "n1".into(),
                dismiss_id: None,
                app_id: "org.example.chat".into(),
                app: "Chat".into(),
                title: "Dana".into(),
                text: "語".repeat(1000),
                timestamp_ms: 1,
                buttons: Vec::new(),
            },
        };
        let body = engine.inner.inline(&long).await.unwrap();
        assert!(body.len() <= MAX_PLAINTEXT);
        let Some(WakePayload::Notification { notification, .. }) = decode_wake_payload(&body)
        else {
            panic!("not a notification");
        };
        assert!(notification.text.chars().count() > 300);

        // Buttons go before any of the text does.
        let button = |id: &str, reply| NotificationButton {
            id: id.into(),
            title: "語".repeat(50),
            reply,
        };
        let WakePayload::Notification {
            mut notification, ..
        } = long
        else {
            unreachable!()
        };
        notification.text = "語".repeat(750);
        notification.buttons = vec![button("0", true)];
        notification
            .buttons
            .extend((1..9).map(|i| button(&i.to_string(), false)));
        let sent = notification.clamped();
        assert_eq!(sent.buttons.len(), MAX_BUTTONS);
        let body = engine
            .inner
            .inline(&WakePayload::Notification {
                from_name: "Ana".into(),
                notification: sent.clone(),
            })
            .await
            .unwrap();
        assert!(body.len() <= MAX_PLAINTEXT);
        let Some(WakePayload::Notification { notification, .. }) = decode_wake_payload(&body)
        else {
            panic!("not a notification");
        };
        assert_eq!(notification.text, sent.text);
        assert!(notification.buttons.len() < MAX_BUTTONS);
        assert_eq!(
            notification.buttons,
            sent.buttons[..notification.buttons.len()]
        );
        assert_eq!(notification.buttons[0].title.chars().count(), 40);
        engine.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn send_clipboard_now_drops_dead_link_and_reconnects() {
        let a_dir = tempfile::tempdir().unwrap();
        let b_dir = tempfile::tempdir().unwrap();
        let a = Engine::start(Config {
            data_dir: a_dir.path().join("data"),
            download_dir: a_dir.path().join("in"),
            default_name: "Ana".into(),
            kind: DeviceKind::Phone,
            receives: ["file", "text", "clipboard", "notification", "call"]
                .map(Into::into)
                .into(),
            network: Network::Local,
            resident: false,
        })
        .await
        .unwrap();
        let b = Engine::start(Config {
            data_dir: b_dir.path().join("data"),
            download_dir: b_dir.path().join("in"),
            default_name: "Ben".into(),
            kind: DeviceKind::Laptop,
            receives: ["file", "text", "clipboard", "notification", "call"]
                .map(Into::into)
                .into(),
            network: Network::Local,
            resident: true,
        })
        .await
        .unwrap();
        let code = b.start_pairing().await.unwrap();
        a.pair(&code).await.unwrap();
        let mut events = b.events();
        assert_eq!(
            a.send_clipboard_now("first".into(), None, true)
                .await
                .unwrap(),
            1
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if matches!(events.recv().await, Ok(Event::Clipboard(c)) if c.item.text == "first")
                {
                    break;
                }
            }
        })
        .await
        .unwrap();

        // Close the peer's side of the active connection so Ana's cached link
        // fails on the next stream open (and must be dropped before redialing).
        let b_conn = b.inner.live(&a.id()).expect("live link on Ben");
        b_conn.close(iroh::endpoint::VarInt::from_u32(0), b"reset");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(
            a.send_clipboard_now("second".into(), None, true)
                .await
                .unwrap(),
            1
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if matches!(events.recv().await, Ok(Event::Clipboard(c)) if c.item.text == "second")
                {
                    break;
                }
            }
        })
        .await
        .unwrap();

        a.shutdown().await;
        b.shutdown().await;
    }
}
