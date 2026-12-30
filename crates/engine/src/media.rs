//! What a device is playing, and pressing its buttons from another one. Like
//! the battery it rides along on a connection and is forgotten with it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use iroh::{EndpointId, endpoint::Connection};
use tokio::{sync::watch, time::Instant};
use tracing::{debug, info};

use crate::{
    Engine, Event,
    continuity::Refused,
    engine::{Inner, REPLY_TIMEOUT},
    proto::{Media, MediaAction, MediaControl, Msg, content},
};

/// Players round and buffer. A larger difference means that someone skipped.
const JUMP_MS: u64 = 2_000;
/// Changing the track changes several things, one after the other.
const PAUSE: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(crate) struct Players {
    own: watch::Sender<Option<Playing>>,
    peers: Mutex<HashMap<EndpointId, Playing>>,
}

/// The position moves on by itself, so nobody has to report it.
#[derive(Clone)]
struct Playing {
    media: Media,
    since: Instant,
}

impl Playing {
    fn new(media: Media) -> Self {
        Self {
            media: media.clamped(),
            since: Instant::now(),
        }
    }

    fn now(&self) -> Media {
        let mut media = self.media.clone();
        if media.playing
            && let Some(position) = &mut media.position_ms
        {
            let passed = self.since.elapsed().as_millis() as f64 * media.rate;
            *position = position.saturating_add(passed as u64);
            if let Some(end) = media.duration_ms {
                *position = (*position).min(end);
            }
        }
        media
    }
}

impl Players {
    pub fn of(&self, peer: &EndpointId) -> Option<Media> {
        self.peers.lock().unwrap().get(peer).map(Playing::now)
    }

    pub fn forget(&self, peer: &EndpointId) {
        self.peers.lock().unwrap().remove(peer);
    }

    /// Has every link check again what its peer may see.
    pub fn recheck(&self) {
        self.own.send_modify(|_| {});
    }
}

impl Engine {
    /// Whether another device shows what plays here. Follow the players only
    /// while this is true, and ask again on every [`Event::PeersChanged`].
    pub fn media_wanted(&self) -> bool {
        self.inner.features().media
            && self
                .inner
                .targets_for(content::MEDIA, false)
                .iter()
                .any(|id| self.inner.live(id).is_some() || self.inner.expire_idle(*id))
    }

    /// Tells the others what plays here: the player that someone who wants
    /// silence means, playing or paused. `None` once there is none, or it is
    /// no longer followed. Report every change except the passing of time.
    pub fn set_media(&self, media: Option<Media>) {
        let playing = media.as_ref().is_some_and(|m| m.playing);
        self.inner.players.own.send_replace(media.map(Playing::new));
        // Two computers have no open link most of the time. The other one may
        // have been asleep when this started, so each new track tries again.
        if playing && self.inner.features().media {
            for id in self.inner.targets_for(content::MEDIA, false) {
                if self.inner.live(&id).is_none() && self.inner.expire_idle(id) {
                    self.inner.clone().spawn_link(id, false);
                }
            }
        }
    }

    /// Presses a button of what [`crate::Peer::media`] shows. The new state
    /// arrives there as well.
    pub async fn control_media(&self, peer: EndpointId, action: MediaAction) -> Result<()> {
        self.inner.check_takes(&[peer], content::MEDIA_CONTROL)?;
        let name = self.inner.peer_name(&peer).unwrap_or_default();
        let player = (self.inner.players.of(&peer))
            .with_context(|| format!("Nothing is playing on {name}"))?
            .player;
        let _pending = self.inner.pending();
        let msg = Msg::data(content::MEDIA_CONTROL, &MediaControl { player, action });
        let sent = async {
            let conn = self.inner.link(peer, false).await?;
            self.inner.request(&conn, &msg).await
        };
        sent.await.map_err(|e| {
            if e.is::<Refused>() {
                e
            } else {
                e.context(format!("{name} can’t be reached."))
            }
        })
    }
}

impl Inner {
    fn shares_media(&self, peer: &EndpointId) -> bool {
        let store = self.store.lock().unwrap();
        store.state.features.media && store.peer(peer).is_some_and(|p| p.share.media)
    }

    /// Whether the link to `peer` is in use for something that plays.
    pub fn is_playing(&self, peer: &EndpointId) -> bool {
        let playing = |p: &Playing| p.media.playing;
        let theirs = self.players.peers.lock().unwrap();
        if theirs.get(peer).is_some_and(playing) {
            return true;
        }
        drop(theirs);
        let ours = self.players.own.borrow().as_ref().is_some_and(playing);
        ours && self.shares_media(peer) && self.check_takes(&[*peer], content::MEDIA).is_ok()
    }

    /// Keeps the peer behind `conn` up to date for as long as this is polled.
    pub async fn share_media(&self, conn: &Connection) {
        let id = conn.remote_id();
        let mut own = self.players.own.subscribe();
        let mut told: Option<Playing> = None;
        let mut hidden = false;
        loop {
            let mut next = own.borrow_and_update().clone();
            // Something that was paused long ago is no news, unless it has
            // been on show there since it played.
            next = next.filter(|p| {
                let shown = || {
                    told.as_ref()
                        .is_some_and(|t| t.media.player == p.media.player)
                };
                self.shares_media(&id) && (p.media.playing || shown())
            });
            let mut failed = false;
            if self.check_takes(&[id], content::MEDIA).is_err() {
                // It keeps what it got before, and shows that again later.
                hidden = true;
            } else if hidden || is_news(next.as_ref(), told.as_ref()) {
                let msg = Msg::data(content::MEDIA, &next.as_ref().map(Playing::now));
                // As for the battery, this never drops a working link.
                let report = self.exchange(conn, &msg);
                match tokio::time::timeout(REPLY_TIMEOUT, report).await {
                    Ok(Ok(Msg::Ack | Msg::Reject { .. })) => {
                        told = next;
                        hidden = false;
                    }
                    _ => {
                        debug!(peer = %id.fmt_short(), "media not delivered");
                        failed = true;
                    }
                }
                tokio::time::sleep(PAUSE).await;
            }
            tokio::select! {
                changed = own.changed() => if changed.is_err() { return; },
                // Old news would offer to pause what stopped long ago.
                _ = tokio::time::sleep(REPLY_TIMEOUT), if failed => {}
            }
        }
    }

    pub fn on_media(&self, from: EndpointId, media: Option<Media>) {
        let mut peers = self.players.peers.lock().unwrap();
        match media {
            Some(media) => drop(peers.insert(from, Playing::new(media))),
            None => drop(peers.remove(&from)),
        }
        drop(peers);
        self.emit(Event::PeersChanged);
    }

    /// Returns false if `from` cannot see what it wants to control.
    pub fn on_media_control(self: &Arc<Self>, from: EndpointId, control: MediaControl) -> bool {
        let current = self
            .players
            .own
            .borrow()
            .as_ref()
            .map(|p| p.media.player.clone());
        if !self.shares_media(&from) || current.as_ref() != Some(&control.player) {
            return false;
        }
        info!(peer = %from.fmt_short(), action = ?control.action, "media button pressed");
        self.emit(Event::MediaControl {
            peer: from,
            control,
        });
        true
    }
}

fn is_news(next: Option<&Playing>, told: Option<&Playing>) -> bool {
    let (Some(next), Some(told)) = (next, told) else {
        return next.is_some() != told.is_some();
    };
    let (next, mut told) = (next.now(), told.now());
    let jumped = match (next.position_ms, told.position_ms) {
        (Some(a), Some(b)) => a.abs_diff(b) >= JUMP_MS,
        (a, b) => a != b,
    };
    told.position_ms = next.position_ms;
    jumped || told != next
}
