//! Rings a device so that someone can find it. The device that asks keeps
//! track of how that goes, so every client shows the same without its own logic.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    sync::Mutex,
    time::Duration,
};

use anyhow::Result;
use iroh::EndpointId;
use tokio_util::task::AbortOnDropHandle;
use tracing::{debug, info};

use crate::{
    Engine, Event, RingEvent, RingStatus,
    continuity::{Parcel, Refused, now_ms},
    engine::{Inner, new_id},
    proto::{Msg, RingRequest, WakePayload, clamp, content},
    wake::Urgency,
};

/// Time to answer. A sleeping phone gets a push and has to connect back.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// Clients ring for five minutes at most, so it is over by now, even if the
/// device could not tell us.
const RING_TIMEOUT: Duration = Duration::from_secs(5 * 60 + 30);
/// How long the outcome stays visible.
const NOTE_TIMEOUT: Duration = Duration::from_secs(60);
/// A push or queued request may arrive long after the search is over.
const MAX_AGE_MS: u64 = 2 * 60 * 1000;

const NO_ANSWER: &str = "Could not ring. It may be off or offline.";

#[derive(Default)]
pub(crate) struct Rings(Mutex<RingState>);

#[derive(Default)]
struct RingState {
    asked: HashMap<EndpointId, Asked>,
    /// Superseded or stopped request IDs, so a late start report cannot revive them.
    ended: HashMap<EndpointId, VecDeque<String>>,
}

impl RingState {
    fn remember_ended(&mut self, peer: EndpointId, id: String) {
        let ids = self.ended.entry(peer).or_default();
        if ids.iter().any(|seen| seen == &id) {
            return;
        }
        if ids.len() >= 16 {
            ids.pop_front();
        }
        ids.push_back(id);
    }

    fn was_ended(&self, peer: &EndpointId, id: &str) -> bool {
        self.ended
            .get(peer)
            .is_some_and(|ids| ids.iter().any(|seen| seen == id))
    }
}

struct Asked {
    id: String,
    phase: Phase,
    status: RingStatus,
    _expiry: AbortOnDropHandle<()>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    Ringing,
    Stopped,
    Failed,
}

impl Engine {
    /// Makes `peer` ring until someone stops it, here with `on` false or
    /// there. Returns at once; [`crate::Peer::ring`] tells how it goes.
    pub fn ring(&self, peer: EndpointId, on: bool) -> Result<()> {
        self.inner.check_takes(&[peer], content::RING)?;
        let id = if on {
            let id = new_id();
            self.inner.track_ring(peer, |_, _| {
                Some((id.clone(), Phase::Waiting, "Asking it to ring".into()))
            });
            id
        } else {
            let mut rings = self.inner.rings.0.lock().unwrap();
            let Some(asked) = rings.asked.get_mut(&peer).filter(|a| a.status.on) else {
                return Ok(());
            };
            asked.status.failed = false;
            asked.status.note = "Stopping".into();
            let id = asked.id.clone();
            drop(rings);
            self.inner.emit(Event::PeersChanged);
            id
        };
        let body = RingRequest {
            id: id.clone(),
            on,
            timestamp_ms: now_ms(),
        };
        let parcel = Parcel {
            image_ms: None,
            msg: Msg::data(content::RING, &body),
            push: Some(WakePayload::Ring {
                from_name: self.name(),
                body,
            }),
            urgency: Urgency::High,
            insist: true,
        };
        let (inner, pending) = (self.inner.clone(), self.inner.pending());
        tokio::spawn(async move {
            let _pending = pending;
            // The link of a phone that just fell asleep looks fine for a while, and Android lets a
            // push start the sound where it refuses a message. So this does not rely on the link.
            let push = async {
                if inner.live(&peer).is_some()
                    && let Some(payload) = &parcel.push
                    && let Some(body) = inner.inline(payload).await
                    && inner.can_push(peer, payload)
                {
                    let topic = payload.topic();
                    inner.push_body(peer, &body, parcel.urgency, topic).await;
                }
            };
            let (_, delivered) = tokio::join!(push, inner.deliver(peer, &parcel));
            if let Err(e) = delivered {
                info!(peer = %peer.fmt_short(), on, "ring request not delivered: {e:#}");
                let refused = e.is::<Refused>().then(|| e.to_string());
                inner.ring_undelivered(peer, &id, on, refused);
            }
        });
        Ok(())
    }

    /// Tells `peer` that the ringing it asked for as `id` started or stopped
    /// here, or why it cannot. For the client that got [`Event::Ring`].
    pub fn report_ring(&self, peer: EndpointId, id: String, on: bool, problem: Option<String>) {
        if self.inner.check_takes(&[peer], content::RINGING).is_err() {
            return;
        }
        let msg = Msg::data(
            content::RINGING,
            &crate::proto::RingReport { id, on, problem },
        );
        let (inner, pending) = (self.inner.clone(), self.inner.pending());
        tokio::spawn(async move {
            let _pending = pending;
            // No push: whoever still waits for the answer is awake.
            let report = async {
                let conn = inner.link(peer, false).await?;
                if inner.request(&conn, &msg).await.is_ok() {
                    return Ok(());
                }
                let conn = inner.link(peer, false).await?;
                inner.request(&conn, &msg).await
            };
            if let Err(e) = report.await {
                debug!(peer = %peer.fmt_short(), "ring report not delivered: {e:#}");
            }
        });
    }
}

impl Inner {
    /// What to show for `peer`, if it was asked to ring lately.
    pub fn ring_status(&self, peer: &EndpointId) -> Option<RingStatus> {
        let rings = self.rings.0.lock().unwrap();
        rings.asked.get(peer).map(|asked| asked.status.clone())
    }

    /// Moves on to the id, phase and note that `next` returns, if any.
    fn track_ring(
        self: &Arc<Self>,
        peer: EndpointId,
        next: impl FnOnce(Option<&Asked>, &RingState) -> Option<(String, Phase, String)>,
    ) {
        let mut rings = self.rings.0.lock().unwrap();
        let Some((id, phase, note)) = next(rings.asked.get(&peer), &rings) else {
            return;
        };
        if let Some(prev) = rings.asked.get(&peer)
            && prev.id != id
        {
            let prev_id = prev.id.clone();
            rings.remember_ended(peer, prev_id);
        }
        if phase == Phase::Stopped {
            rings.remember_ended(peer, id.clone());
        }
        let timeout = match phase {
            Phase::Waiting => ANSWER_TIMEOUT,
            Phase::Ringing => RING_TIMEOUT,
            Phase::Stopped | Phase::Failed => NOTE_TIMEOUT,
        };
        let expiry = tokio::spawn({
            let (this, id) = (self.clone(), id.clone());
            async move {
                tokio::select! {
                    _ = this.shutdown.cancelled() => {}
                    _ = tokio::time::sleep(timeout) => this.expire_ring(peer, id, phase),
                }
            }
        });
        let status = RingStatus {
            on: matches!(phase, Phase::Waiting | Phase::Ringing),
            failed: phase == Phase::Failed,
            note,
        };
        let asked = Asked {
            id,
            phase,
            status,
            _expiry: AbortOnDropHandle::new(expiry),
        };
        rings.asked.insert(peer, asked);
        drop(rings);
        self.emit(Event::PeersChanged);
    }

    fn expire_ring(self: &Arc<Self>, peer: EndpointId, id: String, phase: Phase) {
        let current = |now: Option<&Asked>| now.is_some_and(|a| a.id == id && a.phase == phase);
        let (next, note) = match phase {
            Phase::Waiting => (Phase::Failed, NO_ANSWER),
            Phase::Ringing => (Phase::Stopped, "Stopped ringing"),
            Phase::Stopped | Phase::Failed => {
                let mut rings = self.rings.0.lock().unwrap();
                if current(rings.asked.get(&peer)) {
                    rings.asked.remove(&peer);
                    drop(rings);
                    self.emit(Event::PeersChanged);
                }
                return;
            }
        };
        self.track_ring(peer, |now, _| {
            current(now).then(|| (id.clone(), next, note.into()))
        });
    }

    fn ring_undelivered(
        self: &Arc<Self>,
        peer: EndpointId,
        id: &str,
        on: bool,
        refused: Option<String>,
    ) {
        if !on {
            let still_ringing = {
                let mut rings = self.rings.0.lock().unwrap();
                let asked = rings.asked.get_mut(&peer);
                asked
                    .filter(|a| a.id == id && a.phase == Phase::Ringing)
                    .map(|asked| {
                        asked.status.failed = true;
                        asked.status.note = "Could not reach it to stop".into();
                    })
                    .is_some()
            };
            if still_ringing {
                self.emit(Event::PeersChanged);
            }
            return;
        }
        self.track_ring(peer, |now, _| {
            now.filter(|a| a.id == id && a.phase == Phase::Waiting)?;
            let note = refused.unwrap_or_else(|| NO_ANSWER.into());
            Some((id.to_owned(), Phase::Failed, note))
        });
    }

    /// `peer` wants this device to ring, or to stop.
    pub fn on_ring(&self, peer: EndpointId, id: String, on: bool) {
        info!(peer = %peer.fmt_short(), on, "ring request received");
        self.emit(Event::Ring(RingEvent {
            peer,
            peer_name: self.peer_name(&peer).unwrap_or_default(),
            id,
            on,
        }));
    }

    /// `peer` tells how the ringing that we asked for goes.
    pub fn on_ringing(
        self: &Arc<Self>,
        peer: EndpointId,
        id: String,
        on: bool,
        problem: Option<String>,
    ) {
        info!(peer = %peer.fmt_short(), on, "ring report received");
        self.track_ring(peer, |now, state| {
            let same = now.is_some_and(|a| a.id == id);
            if on {
                if state.was_ended(&peer, &id) {
                    return None;
                }
                // The news that it started can be overtaken by the end of it.
                // One we no longer know of still has to be stoppable.
                now.is_none_or(|a| match a.phase {
                    Phase::Waiting => same,
                    Phase::Ringing => false,
                    Phase::Stopped => !same,
                    Phase::Failed => true,
                })
                .then(|| (id, Phase::Ringing, "Ringing".into()))
            } else if let Some(mut problem) = problem {
                clamp(&mut problem, 200);
                same.then_some((id, Phase::Failed, problem))
            } else {
                same.then(|| (id, Phase::Stopped, "Stopped ringing".into()))
            }
        });
    }
}

/// Only delayed delivery needs a wall-clock check. Two live devices may
/// disagree on the time, and stopping is never too late.
pub(crate) fn is_current(on: bool, timestamp_ms: u64) -> bool {
    !on || now_ms().abs_diff(timestamp_ms) <= MAX_AGE_MS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DeviceKind, Features, dispatch_inline,
        engine::tests::{paired_engines, raw},
        proto::NOT_TAKEN,
    };
    use serde_json::json;
    use tokio::sync::broadcast::Receiver;

    async fn until(what: &str, done: impl Fn() -> bool) {
        let wait = async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(5), wait).await;
        assert!(result.is_ok(), "{what}");
    }

    async fn next_ring(events: &mut Receiver<Event>) -> RingEvent {
        let wait = async {
            loop {
                if let Event::Ring(ring) = events.recv().await.unwrap() {
                    return ring;
                }
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(5), wait).await;
        result.expect("no ring event")
    }

    fn lists_ring(engine: &Engine) -> bool {
        engine.peers()[0].receives.contains(content::RING)
    }

    fn note(engine: &Engine) -> (bool, bool, String) {
        let status = engine.peers()[0].ring.clone().unwrap_or(RingStatus {
            on: false,
            failed: false,
            note: String::new(),
        });
        (status.on, status.failed, status.note)
    }

    /// A phone that can ring, and a laptop that knows it.
    async fn ringable() -> (Engine, Engine, tempfile::TempDir) {
        let (phone, laptop, home) = paired_engines(DeviceKind::Laptop).await;
        phone.inner.link(laptop.id(), false).await.unwrap();
        phone.set_receivable(&[content::RING], true).unwrap();
        until("the phone lists it", || lists_ring(&laptop)).await;
        (phone, laptop, home)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_rings_until_someone_stops_it() {
        let (phone, laptop, _home) = ringable().await;
        let mut events = phone.events();
        assert!(!lists_ring(&phone), "a computer only asks");

        laptop.ring(phone.id(), true).unwrap();
        assert_eq!(note(&laptop), (true, false, "Asking it to ring".into()));
        let ring = next_ring(&mut events).await;
        assert!(ring.on);
        assert_eq!(ring.peer_name, "B");
        phone.report_ring(ring.peer, ring.id.clone(), true, None);
        let ringing = (true, false, "Ringing".to_owned());
        until("it rings", || note(&laptop) == ringing).await;

        // Stopped by the one who asked.
        laptop.ring(phone.id(), false).unwrap();
        let stop = next_ring(&mut events).await;
        assert_eq!((stop.on, &stop.id), (false, &ring.id));
        phone.report_ring(stop.peer, stop.id.clone(), false, None);
        let stopped = (false, false, "Stopped ringing".to_owned());
        until("it stopped", || note(&laptop) == stopped).await;

        // The answers can arrive in either order.
        let inner = &laptop.inner;
        inner.on_ringing(phone.id(), ring.id.clone(), true, None);
        assert_eq!(note(&laptop), stopped);

        // Stopped on the phone, which wants no second stop from here.
        laptop.ring(phone.id(), true).unwrap();
        let again = next_ring(&mut events).await;
        assert_ne!(again.id, ring.id);
        phone.report_ring(again.peer, again.id.clone(), true, None);
        until("it rings again", || note(&laptop) == ringing).await;
        inner.on_ringing(phone.id(), ring.id.clone(), false, None);
        assert_eq!(note(&laptop), ringing, "that was about the last time");
        phone.report_ring(again.peer, again.id, false, None);
        until("stopped there", || note(&laptop) == stopped).await;
        laptop.ring(phone.id(), false).unwrap();
        assert_eq!(note(&laptop), stopped);

        // A delayed start report for an earlier stopped request cannot revive it.
        inner.on_ringing(phone.id(), ring.id, true, None);
        assert_eq!(note(&laptop), stopped);

        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_device_that_does_not_ring_is_not_asked() {
        let (phone, laptop, _home) = ringable().await;
        // As if the news that it was switched off had not arrived yet.
        let receivable = &phone.inner.receivable;
        receivable.lock().unwrap().remove(content::RING);
        laptop.ring(phone.id(), true).unwrap();
        let refused = (false, true, NOT_TAKEN.to_owned());
        until("the refusal shows", || note(&laptop) == refused).await;
        receivable.lock().unwrap().insert(content::RING.into());

        phone.set_receivable(&[content::RING], false).unwrap();
        until("the phone no longer lists it", || !lists_ring(&laptop)).await;
        let error = laptop.ring(phone.id(), true).unwrap_err().to_string();
        assert_eq!(error, "A can’t ring right now");

        // What an older version makes of a request, and of the list.
        let conn = laptop.inner.link(phone.id(), false).await.unwrap();
        let ask = json!({"type": "ring", "id": "r1", "on": true, "timestamp_ms": now_ms()});
        let reply = raw(&conn, ask).await;
        assert!(matches!(reply, Msg::Reject { .. }), "{reply:?}");
        let record = crate::store::PeerRecord::new(
            phone.id(),
            serde_json::from_value(json!({
                "name": "Old", "kind": "phone", "addr": phone.inner.endpoint.addr(),
            }))
            .unwrap(),
            1,
        );
        assert!(!record.takes(content::RING));

        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_one_who_asked_always_hears_back() {
        let (phone, laptop, _home) = ringable().await;
        let (id, inner) = (phone.id(), &laptop.inner);
        let asked = || inner.rings.0.lock().unwrap().asked[&id].id.clone();
        let failed = |note: &str| (false, true, note.to_owned());

        // Nothing comes back, but a late answer still counts.
        laptop.ring(id, true).unwrap();
        let first_id = asked();
        inner.expire_ring(id, first_id.clone(), Phase::Waiting);
        assert_eq!(note(&laptop), failed(NO_ANSWER));
        inner.on_ringing(id, first_id.clone(), true, None);
        assert_eq!(note(&laptop), (true, false, "Ringing".into()));

        // A late start-delivery failure does not masquerade as a stop failure.
        inner.ring_undelivered(id, &first_id, true, None);
        assert_eq!(note(&laptop), (true, false, "Ringing".into()));

        // It cannot be reached to stop it, and can be tried again.
        inner.ring_undelivered(id, &first_id, false, None);
        assert_eq!(
            note(&laptop),
            (true, true, "Could not reach it to stop".into())
        );
        laptop.ring(id, false).unwrap();
        assert_eq!(note(&laptop), (true, false, "Stopping".into()));

        // The phone is gone, and by now it gave up on its own.
        inner.expire_ring(id, first_id.clone(), Phase::Ringing);
        assert_eq!(note(&laptop), (false, false, "Stopped ringing".into()));
        inner.expire_ring(id, first_id, Phase::Stopped);
        assert_eq!(laptop.peers()[0].ring, None);

        // Ringing that this engine forgot about can still be stopped.
        inner.on_ringing(id, "r1".into(), true, None);
        assert_eq!(note(&laptop), (true, false, "Ringing".into()));

        laptop.ring(id, true).unwrap();
        inner.on_ringing(id, asked(), false, Some("Do Not Disturb is on".into()));
        assert_eq!(note(&laptop), failed("Do Not Disturb is on"));

        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[tokio::test]
    async fn withdrawing_ring_keeps_the_request_until_the_final_report() {
        let (phone, laptop, _home) = ringable().await;
        let mut events = phone.events();
        laptop.ring(phone.id(), true).unwrap();
        let ring = next_ring(&mut events).await;
        phone.report_ring(ring.peer, ring.id.clone(), true, None);
        until("it rings", || note(&laptop).2 == "Ringing").await;

        phone.set_receivable(&[content::RING], false).unwrap();
        until("ring was withdrawn", || !lists_ring(&laptop)).await;
        assert!(laptop.ring(phone.id(), false).is_err());
        assert_eq!(note(&laptop), (true, false, "Ringing".into()));

        phone.report_ring(ring.peer, ring.id, false, None);
        until("the final report arrived", || {
            note(&laptop) == (false, false, "Stopped ringing".into())
        })
        .await;
        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[tokio::test]
    async fn live_ringing_tolerates_clock_skew() {
        let (phone, laptop, _home) = ringable().await;
        let mut events = phone.events();
        let skew = 3 * 60 * 1000;
        for timestamp_ms in [now_ms() - skew, now_ms() + skew] {
            let id = new_id();
            let body = json!({"id": id, "on": true, "timestamp_ms": timestamp_ms});
            laptop
                .send_live(phone.id(), content::RING, body.to_string().as_bytes())
                .await
                .unwrap();
            let ring = next_ring(&mut events).await;
            assert!(ring.on);
            assert_eq!(ring.id, id);
        }
        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[tokio::test]
    async fn delayed_delivery_cannot_start_ringing() {
        let (phone, laptop, _home) = ringable().await;
        let mut events = phone.events();
        let body = br#"{"id":"r1","on":true,"timestamp_ms":1}"#;
        let job = laptop.send_data(phone.id(), content::RING, body).unwrap();
        until("expired request refused", || {
            laptop
                .transfers()
                .iter()
                .any(|t| t.id == job && t.phase == crate::Phase::Failed)
        })
        .await;
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(event, Event::Ring(_)));
        }
        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[test]
    fn an_old_push_does_not_ring() {
        let from = iroh::SecretKey::from_bytes(&[7; 32]).public();
        let ring = [content::RING.to_owned()];
        let push = |receives: &[String], on: bool, timestamp_ms: u64| {
            let payload = WakePayload::Ring {
                from_name: "Laptop".into(),
                body: RingRequest {
                    id: "r1".into(),
                    on,
                    timestamp_ms,
                },
            };
            assert_eq!(
                payload.topic(),
                if on { "selo-ring" } else { "selo-ring-stop" }
            );
            let push = json!({"from": {"id": from, "addrs": []}, "payload": payload});
            assert_eq!(push["payload"]["capability"], content::RING);
            assert_eq!(push["payload"]["body"]["on"], on);
            let mut event = None;
            let body = push.to_string();
            let known = |id| id == from;
            assert!(
                dispatch_inline(body.as_bytes(), receives, Features::default(), known, |e| {
                    event = Some(e)
                }),
                "a push that is ignored must not start an engine either"
            );
            let Some(Event::Ring(ring)) = event else {
                return false;
            };
            assert_eq!((ring.on, ring.peer_name.as_str()), (on, "Laptop"));
            true
        };
        let old = now_ms() - MAX_AGE_MS - 1000;
        assert!(push(&ring, true, now_ms()));
        assert!(!push(&ring, true, old));
        assert!(push(&ring, false, old), "stopping is never too late");
        assert!(!push(&[], true, now_ms()), "switched off");
    }
}
