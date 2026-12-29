//! Battery levels. They ride along on a connection that is up anyway and are
//! forgotten with it: not worth a push, a dial, or a retry.

use std::{collections::HashMap, sync::Mutex};

use iroh::{EndpointId, endpoint::Connection};
use tokio::sync::watch;
use tracing::debug;

use crate::{
    Engine, Event,
    engine::{Inner, REPLY_TIMEOUT},
    proto::{self, Battery, Msg, content},
};

/// Batteries report every percent, which is more than the others care about.
const STEP: u8 = 3;

#[derive(Default)]
pub(crate) struct Batteries {
    own: watch::Sender<Option<Battery>>,
    peers: Mutex<HashMap<EndpointId, Battery>>,
}

impl Batteries {
    pub fn of(&self, peer: &EndpointId) -> Option<Battery> {
        self.peers.lock().unwrap().get(peer).copied()
    }

    pub fn forget(&self, peer: &EndpointId) {
        self.peers.lock().unwrap().remove(peer);
    }

    /// Has every link check again whether its peer wants to know.
    pub fn recheck(&self) {
        self.own.send_modify(|_| {});
    }
}

impl Engine {
    /// Whether a connected device shows our battery. Follow the battery only
    /// while this is true, and ask again on every [`Event::PeersChanged`].
    pub fn battery_wanted(&self) -> bool {
        let targets = self.inner.targets_for(content::BATTERY, false);
        targets.iter().any(|id| self.inner.live(id).is_some())
    }

    /// Tells connected devices, now and as they connect. `None` once the level
    /// is no longer followed.
    pub fn set_battery(&self, battery: Option<Battery>) {
        self.inner.batteries.own.send_if_modified(|own| {
            let changed = *own != battery;
            *own = battery;
            changed
        });
    }
}

impl Inner {
    /// Keeps the peer behind `conn` up to date for as long as this is polled.
    pub async fn share_battery(&self, conn: &Connection) {
        let id = conn.remote_id();
        let mut own = self.batteries.own.subscribe();
        let mut told = None;
        loop {
            let battery = *own.borrow_and_update();
            if !self
                .store
                .lock()
                .unwrap()
                .peer(&id)
                .is_some_and(|p| p.takes(content::BATTERY))
            {
                told = None;
            } else if let Some(battery) = battery.filter(|b| is_news(b, told)) {
                let msg = Msg::data(content::BATTERY, &battery);
                // A missing battery receipt is no reason to drop a working link.
                let report = async {
                    let (mut send, mut recv) = self.open_request(conn, &msg, msg.body()).await?;
                    send.finish()?;
                    proto::read_msg(&mut recv).await
                };
                match tokio::time::timeout(REPLY_TIMEOUT, report).await {
                    Ok(Ok(Msg::Ack)) => told = Some(battery),
                    _ => debug!(peer = %id.fmt_short(), "battery level not delivered"),
                }
            }
            if own.changed().await.is_err() {
                return;
            }
        }
    }

    pub fn on_battery(&self, from: EndpointId, mut battery: Battery) {
        battery.percent = battery.percent.min(100);
        self.batteries.peers.lock().unwrap().insert(from, battery);
        self.emit(Event::PeersChanged);
    }
}

fn is_news(battery: &Battery, told: Option<Battery>) -> bool {
    told.is_none_or(|told| {
        told.charging != battery.charging || told.percent.abs_diff(battery.percent) >= STEP
    })
}
