//! Clipboard, notifications and calls. Unlike a transfer, none of these is
//! worth a queue: each device gets one attempt, over whatever costs it least.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use iroh::{
    EndpointId,
    endpoint::{Connection, SendStream},
};
use ring::digest::{SHA256, digest};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::{
    ActionEvent, CallEvent, ClipboardEvent, Engine, Event, NotificationApps, NotificationEvent,
    engine::{Inner, NotPaired, REPLY_TIMEOUT, new_id},
    proto::{
        self, CallAlert, CallPhase, Clipboard, Features, Msg, NotificationAction,
        RemoteNotification, Wake, WakePayload, clamp, content,
    },
    transfer::reply,
    wake::{PushResult, Urgency},
};

const MAX_CLIPBOARD: usize = 256 * 1024;
/// Push services take 4096 bytes, and encryption and headers need some.
const MAX_INLINE: usize = 3200;

#[derive(Default)]
pub(crate) struct Continuity {
    clipboard: Mutex<Option<LastClipboard>>,
    ended_call: Mutex<Option<String>>,
    /// Held while a button of ours is pressed for another device.
    acting: tokio::sync::Mutex<()>,
}

struct LastClipboard {
    event: ClipboardEvent,
    recipients: Option<Vec<EndpointId>>,
    /// Setting the system clipboard reports it as a new copy. Recognising the
    /// text is what keeps two devices from sending it back and forth.
    hash: [u8; 32],
}

/// The peer answered that it does not take this.
#[derive(Debug)]
struct Refused(String);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Refused {}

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
        self.inner.announce_list();
    }

    /// Changes what this client can make use of, from [`content`] or its own,
    /// after [`crate::Config::receives`]. The others hear about it and send
    /// only what is listed. That can wake a phone, so it is for lasting changes.
    pub fn set_receivable(&self, names: &[&str], on: bool) {
        {
            let mut list = self.inner.receivable.lock().unwrap();
            if on {
                let names = names.iter().filter(|name| content::is_name(name));
                list.extend(names.map(|&name| name.to_owned()));
            } else {
                list.retain(|name| !names.contains(&name.as_str()));
            }
        }
        self.inner.announce_list();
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
        let recipients = targets.clone();
        let targets = match targets {
            Some(ids) => {
                self.inner.check_takes(&ids, content::CLIPBOARD)?;
                // Older recipients can forward this text to a third device on reconnect.
                let store = self.inner.store.lock().unwrap();
                for id in &ids {
                    let peer = store.peer(id).context("this device is not paired")?;
                    if !peer.private_clipboard {
                        bail!(
                            "Update Selo on {} and reconnect before sending clipboard text to just that device.",
                            peer.name
                        );
                    }
                }
                ids
            }
            None => self.inner.targets_for(content::CLIPBOARD, explicit),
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
                recipients,
                event: ClipboardEvent {
                    peer: self.id(),
                    peer_name: from_name.clone(),
                    item: item.clone(),
                    from_greeting: false,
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
        let msg = Msg::NotificationAction(action);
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
    pub fn features(&self) -> Features {
        self.store.lock().unwrap().state.features
    }

    /// What this device takes right now.
    pub fn receives(&self) -> BTreeSet<String> {
        let features = self.features();
        let mut list = self.receivable.lock().unwrap().clone();
        list.retain(|content| features.allow(content));
        list
    }

    /// Whether this device takes `content` right now.
    fn takes(&self, content: &str) -> bool {
        self.features().allow(content) && self.receivable.lock().unwrap().contains(content)
    }

    /// Everything gets an answer. Silence looks like a broken link, and the
    /// sender would try again.
    pub fn refuses(&self, msg: &Msg) -> bool {
        msg.content().is_some_and(|content| !self.takes(content))
    }

    fn latest_clipboard(&self) -> Option<ClipboardEvent> {
        let last = self.continuity.clipboard.lock().unwrap();
        last.as_ref().map(|l| l.event.clone())
    }

    /// What a greeting carries for a device that was away.
    pub fn clipboard_for_greeting(&self, peer: &EndpointId) -> Option<Clipboard> {
        let private = {
            let store = self.store.lock().unwrap();
            let record = store.peer(peer)?;
            if !store.state.features.clipboard
                || !record.share.clipboard
                || !record.takes(content::CLIPBOARD)
            {
                return None;
            }
            record.private_clipboard
        };
        // Only the origin knows which devices were selected for this copy.
        let last = self.continuity.clipboard.lock().unwrap();
        let last = last.as_ref()?;
        (last.event.item.origin == self.id()
            && last
                .recipients
                .as_ref()
                .is_none_or(|ids| private && ids.contains(peer)))
        .then(|| last.event.item.clone())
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
            match self.request(&conn, &parcel.msg).await {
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
        if can_wake && let Some(body) = self.inline(&parcel.push).await {
            let topic = parcel.push.topic();
            if self.push_body(id, &body, parcel.urgency, topic).await == Some(PushResult::Sent) {
                return Ok(());
            }
        } else if can_wake {
            wake = parcel.insist;
        }
        // Push may be down on a working LAN. A large automatic copy also
        // needs a real connection before we can count it as delivered.
        let fresh = self.link(id, wake).await?;
        self.request(&fresh, &parcel.msg).await
    }

    /// Sends one message and waits until the peer has handled it.
    pub async fn request(&self, conn: &Connection, msg: &Msg) -> Result<()> {
        let work = async {
            let (mut send, mut recv) = conn.open_bi().await?;
            proto::write_msg(&mut send, msg).await?;
            send.finish()?;
            match proto::read_msg(&mut recv).await? {
                Msg::Ack => Ok(()),
                Msg::Reject { reason, .. } => Err(Refused(reason).into()),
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
        if payload.content().is_some_and(|c| !self.takes(c)) {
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
        let hash = hash(&item.text);
        let mut event = ClipboardEvent {
            peer,
            peer_name,
            item,
            from_greeting,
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
                recipients: None,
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
        let key = format!("action-{}-{}", from.fmt_short(), action.id);
        // It can come again over a new connection while we are still at it.
        let _acting = self.continuity.acting.lock().await;
        {
            let store = self.store.lock().unwrap();
            if store.state.completed.contains(&key) {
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
        store.complete(&key);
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
    fn targets_for(&self, content: &str, explicit: bool) -> Vec<EndpointId> {
        let store = self.store.lock().unwrap();
        store
            .state
            .peers
            .iter()
            .filter(|p| (explicit || p.share.allow(content)) && p.takes(content))
            .map(|p| p.id)
            .collect()
    }

    pub fn check_takes(&self, ids: &[EndpointId], content: &str) -> Result<()> {
        let store = self.store.lock().unwrap();
        for id in ids {
            let peer = store.peer(id).context("this device is not paired")?;
            if !peer.takes(content) {
                let what = match content {
                    content::FILE => "files",
                    content::TEXT => "text",
                    content::CLIPBOARD => "copied text",
                    content::NOTIFICATION_ACTION => "replies to notifications",
                    _ => "this",
                };
                bail!("{} doesn’t accept {what} right now", peer.name);
            }
        }
        Ok(())
    }
}

pub(crate) async fn refuse(send: &mut SendStream) -> Result<()> {
    let (reason, code) = (proto::NOT_TAKEN.into(), Some(proto::CODE_NOT_TAKEN.into()));
    reply(send, &Msg::Reject { reason, code }).await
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
    use crate::{Config, DeviceKind, Network, NotificationButton, proto::MAX_BUTTONS};

    #[tokio::test]
    async fn pushes_stay_small() {
        let home = tempfile::tempdir().unwrap();
        let engine = Engine::start(Config {
            data_dir: home.path().join("data"),
            download_dir: home.path().join("in"),
            default_name: "Ana".into(),
            kind: DeviceKind::Laptop,
            receives: crate::content::BASIC.map(Into::into).into(),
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
        assert!(body.len() < MAX_INLINE);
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
        assert!(body.len() < MAX_INLINE);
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
            receives: crate::content::BASIC.map(Into::into).into(),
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
            receives: crate::content::BASIC.map(Into::into).into(),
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
