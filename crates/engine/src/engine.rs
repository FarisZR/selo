use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use data_encoding::HEXLOWER;
use futures_util::{
    FutureExt, StreamExt,
    future::{join_all, select_ok},
};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr, Watcher,
    address_lookup::AddressLookup,
    endpoint::{
        ConnectError, Connection, ConnectionError, PortmapperConfig, QuicTransportConfig,
        RecvStream, SendStream, VarInt, presets,
    },
};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use tokio::{
    sync::{Notify, broadcast, watch},
    task::JoinSet,
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};
use tracing::{debug, info, warn};

use crate::{
    Config, Event, Network, Peer, Source, Transfer,
    battery::Batteries,
    continuity::{Continuity, now_ms, refuse},
    files,
    media::Players,
    mesh::{Applied, MeshSync},
    pairing::PairLink,
    proto::{
        self, ALPN_INTRO, ALPN_LINK, ALPN_PAIR, Data, DeviceInfo, Msg, TOPIC_WAKE, Wake,
        WakeTarget, content,
    },
    ringing::Rings,
    store::{FailedSend, PeerVersion, Queued, Store, clean_name, load_or_create_key},
    transfer::Job,
    wake::{self, PushResult, Urgency},
};

pub(crate) const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
/// Shorter timeout for the relay-first attempt so an offline LAN peer falls
/// back to direct IP and mDNS quickly.
const RELAY_DIAL_TIMEOUT: Duration = Duration::from_secs(5);
const LAN_DIAL_TIMEOUT: Duration = Duration::from_secs(3);
/// How long to look for a peer that can only be dialled.
const LINK_TIMEOUT: Duration = Duration::from_secs(20);
const PAIR_RETRY_AFTER: Duration = Duration::from_secs(3);
const MAX_DIRECT_ADDRS: usize = 8;
/// For each of several direct addresses, tried in turn.
const ROUTE_DIAL_TIMEOUT: Duration = Duration::from_secs(2);
/// A sleeping phone needs time for the push, its start, and its dial back.
const WAKE_TIMEOUT: Duration = Duration::from_secs(45);
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(8);
const IDLE_LINK: Duration = Duration::from_secs(60);
/// Once one device knows that we leave, the others get this long to hear it
/// from us.
const LEAVE_GRACE: Duration = Duration::from_secs(3);
/// A wake-up is stored by the push service until delivered, so repeating it
/// is a safety net, not the mechanism.
const WAKE_REPEAT_MIN: Duration = Duration::from_secs(45);
const WAKE_REPEAT_MAX: Duration = Duration::from_secs(6 * 3600);
const READY_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// An interrupted transfer counts as live this long before the host may
/// shut down and leave the rest to the queue.
const STALL_GRACE: Duration = Duration::from_secs(75);
const SCOUT_AFTER: Duration = Duration::from_millis(1500);
const RELAY_WAIT: Duration = Duration::from_secs(4);
const LINGER: Duration = Duration::from_secs(8);
const STREAM_WINDOW: u32 = 8 * 1024 * 1024;

/// The peer answered that it does not know us.
#[derive(Debug)]
pub(crate) struct NotPaired;
impl std::fmt::Display for NotPaired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no longer paired")
    }
}
impl std::error::Error for NotPaired {}

enum Farewell {
    /// It tells the others.
    Heard,
    /// It has no one to tell, so it is told once we do leave.
    Apart,
}

#[derive(Clone)]
pub struct Engine {
    pub(crate) inner: Arc<Inner>,
}

#[derive(Clone)]
enum LinkOutcome {
    Connected(Connection),
    NotPaired,
    Failed(String),
}

struct DialInFlight {
    result: watch::Receiver<Option<LinkOutcome>>,
    wake: Arc<Notify>,
}

// A cancelled or losing direct dial must close its temporary socket.
// Only a normal link takes ownership of it after greeting.
struct LocalDial(Option<Endpoint>);

impl Drop for LocalDial {
    fn drop(&mut self) {
        if let Some(endpoint) = self.0.take() {
            tokio::spawn(async move { endpoint.close().await });
        }
    }
}

pub(crate) struct Inner {
    pub config: Config,
    pub store: Mutex<Store>,
    secret_key: SecretKey,
    pub endpoint: Endpoint,
    pub invitation: Mutex<Option<crate::once::Invitation>>,
    pub relay: Mutex<crate::relay::RelayHealth>,
    pub relay_change: tokio::sync::Mutex<()>,
    pub relay_changed: Notify,
    network_changed: Notify,
    http: reqwest::Client,
    links: Mutex<HashMap<EndpointId, Connection>>,
    linked: broadcast::Sender<EndpointId>,
    dialing: Mutex<HashMap<EndpointId, DialInFlight>>,
    pub wakes: Mutex<HashMap<EndpointId, (Instant, Duration)>>,
    readied: Mutex<HashMap<EndpointId, Instant>>,
    pub jobs: Mutex<Vec<Arc<Job>>>,
    pub events: broadcast::Sender<Event>,
    pairing_secret: Mutex<Option<[u8; 16]>>,
    pub continuity: Continuity,
    pub batteries: Batteries,
    pub players: Players,
    pub rings: Rings,
    /// What this client can make use of, whatever the user switched off.
    pub receivable: Mutex<BTreeSet<String>>,
    pub inbox_names: BTreeSet<String>,
    pub inbox_changed: Notify,
    pending: AtomicUsize,
    /// Held while copies of lent files are made or removed.
    pub(crate) spool: Mutex<()>,
    last_activity: Mutex<Instant>,
    started: tokio::time::Instant,
    pub shutdown: CancellationToken,
}

/// Dials again when only the order of the routes changed under us.
pub(crate) async fn connect(
    endpoint: &Endpoint,
    addr: &EndpointAddr,
    alpn: &[u8],
) -> Result<Connection, ConnectError> {
    for _ in 0..3 {
        match endpoint.connect(addr.clone(), alpn).await {
            Err(e) if proto::route_changed(&e) => debug!("route changed while dialing"),
            result => return result,
        }
    }
    endpoint.connect(addr.clone(), alpn).await
}

/// Keeps [`Engine::is_busy`] true while background work is under way.
pub(crate) struct Pending(Arc<Inner>);
impl Drop for Pending {
    fn drop(&mut self) {
        self.0.pending.fetch_sub(1, Ordering::Relaxed);
        self.0.touch();
        self.0.check_relay();
    }
}

impl Engine {
    pub async fn start(config: Config) -> Result<Self> {
        Self::start_with_inbox(config, &[]).await
    }

    /// Deliver these names as bytes even when a typed adapter is available.
    /// The receive list still decides which names are enabled.
    pub async fn start_with_inbox(config: Config, inbox: &[String]) -> Result<Self> {
        let receivable: BTreeSet<_> = config.receives.iter().cloned().collect();
        if receivable.len() > content::MAX_NAMES
            || inbox.len() > content::MAX_NAMES
            || receivable
                .iter()
                .chain(inbox)
                .any(|name| !content::is_name(name))
        {
            bail!("Invalid receive list");
        }
        let key = load_or_create_key(&config.data_dir)?;
        let mut store = Store::open(&config.data_dir)?;
        // A byte inbox needs the paired link. Advertise this on the next
        // ordinary connection without waking anyone to update a preference.
        if let Some(target) = &mut store.state.wake {
            target.inline = inbox.is_empty();
        }
        std::fs::create_dir_all(&config.download_dir)
            .with_context(|| format!("cannot use {}", config.download_dir.display()))?;
        files::clean_partials(&config.download_dir);
        crate::data::clean_inbox(&config.data_dir, &store.state.inbox);

        let transport = QuicTransportConfig::builder()
            .stream_receive_window(VarInt::from_u32(STREAM_WINDOW))
            .receive_window(VarInt::from_u32(2 * STREAM_WINDOW))
            .send_window(u64::from(STREAM_WINDOW))
            .max_idle_timeout(Some(Duration::from_secs(20).try_into()?))
            .build();
        let builder = match &config.network {
            Network::Internet { relays } if relays.is_empty() => Endpoint::builder(presets::N0)
                .relay_mode(crate::relay::mode(store.state.relay.clone())),
            Network::Internet { relays } => {
                Endpoint::builder(presets::N0).relay_mode(RelayMode::custom(relays.iter().cloned()))
            }
            Network::Local => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
        };
        let endpoint = builder
            .secret_key(key.clone())
            .alpns(vec![
                ALPN_LINK.to_vec(),
                ALPN_PAIR.to_vec(),
                proto::ALPN_ONCE.to_vec(),
                ALPN_INTRO.to_vec(),
            ])
            .transport_config(transport)
            .bind()
            .await
            .context("could not open a network socket")?;
        if config.resident && matches!(config.network, Network::Internet { .. }) {
            // Desktop daemons advertise for their whole lifetime. Phones
            // advertise only while their connection service holds the link.
            match MdnsAddressLookup::builder()
                .discovery_cadence(Duration::from_secs(120))
                .build(endpoint.id())
            {
                Ok(mdns) => endpoint.address_lookup()?.add(mdns),
                Err(e) => warn!("local discovery is off: {e}"),
            }
        }
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(endpoint.tls_config().clone())
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(8))
            .build()?;

        let queue = std::mem::take(&mut store.state.queue);
        let failures = store.state.failed_sends.clone();
        let inner = Arc::new(Inner {
            config,
            store: Mutex::new(store),
            secret_key: key,
            endpoint,
            invitation: Default::default(),
            relay: Default::default(),
            relay_change: Default::default(),
            relay_changed: Notify::new(),
            network_changed: Notify::new(),
            http,
            links: Default::default(),
            linked: broadcast::channel(64).0,
            dialing: Default::default(),
            wakes: Default::default(),
            readied: Default::default(),
            jobs: Default::default(),
            events: broadcast::channel(1024).0,
            pairing_secret: Default::default(),
            continuity: Default::default(),
            batteries: Default::default(),
            players: Default::default(),
            rings: Default::default(),
            receivable: Mutex::new(receivable),
            inbox_names: inbox.iter().cloned().collect(),
            inbox_changed: Notify::new(),
            pending: AtomicUsize::new(0),
            spool: Default::default(),
            last_activity: Mutex::new(Instant::now()),
            started: tokio::time::Instant::now(),
            shutdown: CancellationToken::new(),
        });
        for failure in failures {
            inner.add_job(Job::from_failure(failure));
        }
        // No transfer may rewrite the queue until the entire batch is in memory.
        let had_queue = !queue.is_empty();
        let pending: Vec<_> = queue.into_iter().filter_map(|q| inner.resume(q)).collect();
        inner.clean_spool();
        if had_queue {
            inner.save_queue();
        }
        for job in pending {
            tokio::spawn(inner.clone().run_outgoing(job));
        }
        if inner.config.kind.mobile() {
            inner.remember_image();
        } else {
            inner.discard_images(None);
        }
        tokio::spawn(inner.clone().accept_loop());
        if matches!(inner.config.network, Network::Internet { .. }) {
            tokio::spawn(inner.clone().watch_relay());
        }
        Ok(Self { inner })
    }

    /// Closes connections cleanly. Unfinished transfers stay queued.
    pub async fn shutdown(&self) {
        {
            let links = self.inner.links.lock().unwrap();
            self.inner.shutdown.cancel();
            if !links.is_empty() {
                let mut store = self.inner.store.lock().unwrap();
                for id in links.keys() {
                    if let Some(peer) = store.peer_mut(id) {
                        peer.last_seen_ms = Some(now_ms());
                    }
                }
                store.save_logged();
            }
        }
        self.inner.endpoint.close().await;
    }

    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    pub fn id(&self) -> EndpointId {
        self.inner.id()
    }

    /// Names the group of devices that trust each other, once there is one.
    pub fn mesh_id(&self) -> Option<String> {
        self.inner.store.lock().unwrap().state.mesh_id.clone()
    }

    pub fn name(&self) -> String {
        self.inner.name()
    }

    pub fn download_dir(&self) -> &Path {
        &self.inner.config.download_dir
    }

    /// Renames this device; peers see it on the next connection.
    pub fn set_name(&self, name: &str) {
        let name = clean_name(name);
        {
            let mut store = self.inner.store.lock().unwrap();
            store.state.name = (!name.is_empty()).then_some(name);
            store.save_logged();
        }
        self.inner.greet_linked();
    }

    pub fn peers(&self) -> Vec<Peer> {
        let shows_battery = self.inner.takes(content::BATTERY);
        let shows_media = self.inner.takes(content::MEDIA);
        let links = self.inner.links.lock().unwrap();
        let store = self.inner.store.lock().unwrap();
        store
            .state
            .peers
            .iter()
            .map(|p| {
                let connected = links.get(&p.id).is_some_and(|c| c.close_reason().is_none());
                Peer {
                    id: p.id,
                    name: p.name.clone(),
                    kind: p.kind,
                    connected,
                    same_hardware: p.mark.is_some() && p.mark == self.inner.config.mark,
                    last_seen_ms: p.last_seen_ms,
                    ring: self.inner.ring_status(&p.id),
                    version_note: p.version.note(),
                    share: p.share,
                    receives: p.takes_all(),
                    battery: (self.inner.batteries.of(&p.id))
                        .filter(|_| connected && shows_battery),
                    media: (self.inner.players.of(&p.id)).filter(|_| connected && shows_media),
                }
            })
            .collect()
    }

    pub fn transfers(&self) -> Vec<Arc<Transfer>> {
        self.inner
            .jobs
            .lock()
            .unwrap()
            .iter()
            .map(|j| j.snapshot())
            .collect()
    }

    /// Forgets finished transfers. The files stay.
    pub fn clear_finished(&self) {
        self.inner
            .jobs
            .lock()
            .unwrap()
            .retain(|j| !j.snapshot().phase.is_final());
        self.inner.save_queue();
    }

    /// Opens this device for pairing and returns the link to show. Each link
    /// works once, until [`Engine::stop_pairing`] or the next link.
    pub async fn start_pairing(&self) -> Result<String> {
        {
            let mut store = self.inner.store.lock().unwrap();
            if store.state.mesh_id.is_none() {
                store.state.ensure_mesh();
                store.save()?;
            }
        }
        let secret: [u8; 16] = rand::random();
        *self.inner.pairing_secret.lock().unwrap() = Some(secret);
        PairLink::new(self.inner.addr().await, secret).encode()
    }

    pub fn stop_pairing(&self) {
        *self.inner.pairing_secret.lock().unwrap() = None;
    }

    /// Pairs with the device that shows `link`.
    pub async fn pair(&self, link: &str) -> Result<Peer> {
        let _pending = self.inner.pending();
        let link = PairLink::decode(link)?;
        if link.addr.id == self.id() {
            bail!("This is the code of this device. Scan the one on the other device");
        }
        let (conn, _socket) = self.inner.connect_pairing(&link.addr).await?;
        let host = conn.remote_id();
        let exchange = async {
            let (mut send, mut recv) = conn.open_bi().await?;
            // The host may still refuse. Only the first greeting after that
            // tells it our mark.
            let me = DeviceInfo {
                mark: None,
                ..self.inner.device_info(self.inner.addr().await)
            };
            let secret = HEXLOWER.encode(&link.secret);
            let mesh_id = {
                let store = self.inner.store.lock().unwrap();
                store.state.populated_mesh(self.id(), &host)
            };
            let hello = Msg::Pair {
                secret,
                device: me,
                mesh_id,
            };
            proto::write_msg(&mut send, &hello).await?;
            anyhow::Ok((proto::read_msg(&mut recv).await?, send, recv))
        };
        // Closing the main endpoint doesn't stop a temporary socket.
        let shutdown = &self.inner.shutdown;
        let reply = tokio::time::timeout(REPLY_TIMEOUT, exchange);
        let reply = shutdown.run_until_cancelled(reply).await;
        let Some(Ok(Ok((Msg::Paired { device, mesh }, mut send, mut recv)))) = reply else {
            bail!("The pairing code has expired. Show a new one on the other device");
        };
        let (peer, joined) = self.inner.join(host, device, mesh.as_ref())?;
        if let (Some(theirs), true) = (&mesh, joined) {
            // The host needs our word for it, to be trusted by devices that
            // meet us first. If this gets lost, a later greeting repeats it.
            let answer = async {
                let ours = self.inner.mesh_for(&host).context("not in a mesh")?;
                proto::write_msg(&mut send, &Msg::MeshSync(ours.clone())).await?;
                send.finish()?;
                let Msg::Ack = proto::read_msg(&mut recv).await? else {
                    bail!("unexpected message");
                };
                self.inner.mark_synced(&host, &[theirs, &ours]);
                Ok(())
            };
            let answer = tokio::time::timeout(REPLY_TIMEOUT, answer);
            if let Some(Ok(Err(e))) = shutdown.run_until_cancelled(answer).await {
                debug!("the host does not know our mesh yet: {e:#}");
            }
        }
        conn.close(proto::CLOSE_NORMAL, b"paired");
        self.inner.gossip(true);
        Ok(peer)
    }

    /// Removes a device here and, if it belongs to the mesh, on all others.
    pub async fn unpair(&self, id: EndpointId) {
        let link = self.inner.links.lock().unwrap().get(&id).cloned();
        self.inner.cancel_jobs(&id);
        {
            // First, so that the removal is not forgotten if we stop here.
            let mut store = self.inner.store.lock().unwrap();
            if store.state.revoke(&self.inner.secret_key, id) {
                store.save_logged();
            }
        }
        if let Some(conn) = link {
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                let (mut send, _recv) = conn.open_bi().await?;
                proto::write_msg(&mut send, &Msg::Unpair).await?;
                send.finish()?;
                let _ = send.stopped().await;
                anyhow::Ok(())
            })
            .await;
        }
        self.inner.remove_peer(&id);
        self.inner.gossip(true);
    }

    /// Leaves all paired devices. At least one has to hear about it, to tell
    /// those we cannot reach. Returns false, with nothing changed, if none
    /// did. With `anyway` it leaves all the same, after a brief attempt.
    pub async fn leave(&self, anyway: bool) -> Result<bool> {
        let _pending = self.inner.pending();
        let mut farewells = JoinSet::new();
        for peer in self.peers() {
            farewells.spawn(self.inner.clone().say_farewell(peer.id));
        }
        let limit = if anyway { LEAVE_GRACE } else { WAKE_TIMEOUT };
        let timeout = tokio::time::sleep(limit);
        tokio::pin!(timeout);
        let (mut told, mut missed) = (false, false);
        loop {
            tokio::select! {
                result = farewells.join_next() => match result {
                    Some(Ok(Ok(Farewell::Heard))) => {
                        if !told {
                            told = true;
                            timeout.as_mut().reset(tokio::time::Instant::now() + LEAVE_GRACE);
                        }
                    }
                    Some(Ok(Ok(Farewell::Apart))) => {}
                    Some(_) => missed = true,
                    None => break,
                },
                _ = &mut timeout => {
                    missed = true;
                    break;
                }
            }
        }
        if missed && !told && !anyway {
            return Ok(false);
        }
        drop(farewells);
        self.inner.unpair_outsiders().await;
        // First, or they fail because their device is gone.
        for peer in self.peers() {
            self.inner.cancel_jobs(&peer.id);
        }
        let (removed, saved) = {
            let mut store = self.inner.store.lock().unwrap();
            (store.state.leave(), store.save())
        };
        self.inner.settle(Applied {
            removed,
            ..Default::default()
        });
        saved.map(|()| true)
    }

    /// Sends files and folders.
    pub fn send_paths(&self, peer: EndpointId, paths: &[PathBuf]) -> Result<String> {
        self.send(peer, files::collect(paths)?)
    }

    /// Sends files that are already open.
    pub fn send(&self, peer: EndpointId, sources: Vec<Source>) -> Result<String> {
        if sources.is_empty() {
            bail!("there are no files to send");
        }
        self.inner
            .enqueue(peer, new_id(), sources, None, None, None)
    }

    pub fn send_text(&self, peer: EndpointId, text: String) -> Result<String> {
        if text.len() > 4 * 1024 * 1024 {
            bail!("this text is too long, send it as a file");
        }
        self.inner
            .enqueue(peer, new_id(), Vec::new(), Some(text), None, None)
    }

    /// Sends the same files to several devices, one transfer each.
    pub fn send_many(&self, peers: &[EndpointId], sources: Vec<Source>) -> Result<Vec<String>> {
        self.inner.check_takes(peers, content::FILE)?;
        peers
            .iter()
            .map(|peer| self.send(*peer, sources.clone()))
            .collect()
    }

    pub fn send_paths_many(&self, peers: &[EndpointId], paths: &[PathBuf]) -> Result<Vec<String>> {
        self.send_many(peers, files::collect(paths)?)
    }

    /// Retain files imported into the app's own storage. Each recipient owns
    /// a link, so cancelling one transfer never removes another's source.
    pub fn send_staged_many(&self, peers: &[EndpointId], paths: &[PathBuf]) -> Result<Vec<String>> {
        self.inner.check_takes(peers, content::FILE)?;
        if paths.is_empty() || peers.is_empty() {
            bail!("Choose files and a device");
        }
        let mut prepared = Vec::new();
        let mut dirs = Vec::new();
        let mut ids = Vec::new();
        let queue = || -> Result<()> {
            for &peer in peers {
                let id = new_id();
                let dir = self.spool_dir().join(&id);
                std::fs::create_dir_all(&dir)?;
                dirs.push(dir.clone());
                let mut sources = Vec::new();
                for (i, path) in paths.iter().enumerate() {
                    if !path.symlink_metadata()?.is_file() {
                        bail!("Choose a regular file");
                    }
                    let name = path.file_name().context("Missing file name")?;
                    let link = dir.join(i.to_string());
                    std::fs::hard_link(path, &link)?;
                    sources.push(Source::open(&link, name.to_string_lossy().into_owned())?);
                }
                prepared.push((peer, id, sources));
            }
            for (peer, id, sources) in prepared {
                ids.push(self.inner.enqueue(peer, id, sources, None, None, None)?);
            }
            Ok(())
        };
        queue().inspect_err(|_| {
            // Unpairing can race preparation. Keep only links owned by jobs.
            for dir in &dirs[ids.len()..] {
                let _ = std::fs::remove_dir_all(dir);
            }
        })?;
        Ok(ids)
    }

    pub fn send_text_many(&self, peers: &[EndpointId], text: String) -> Result<Vec<String>> {
        self.inner.check_takes(peers, content::TEXT)?;
        peers
            .iter()
            .map(|peer| self.send_text(*peer, text.clone()))
            .collect()
    }

    /// Folder for data that must be copied before it can be sent.
    pub fn spool_dir(&self) -> PathBuf {
        spool_dir(&self.inner.config.data_dir)
    }

    pub fn cancel(&self, transfer: &str) {
        self.inner.cancel_where(|job| job.id == transfer);
    }

    /// Makes unfinished outgoing transfers independent of this process by
    /// copying anything that was only lent to it. Call before shutting down.
    pub fn park(&self) {
        let jobs = self.inner.jobs.lock().unwrap().clone();
        for job in jobs {
            if let Err(e) = self.inner.save_lent(&job) {
                job.fail(
                    &self.inner,
                    format!("Could not keep transfer for later: {e:#}"),
                );
                job.cancel.cancel();
            }
        }
        self.inner.save_queue();
    }

    /// True while stopping the engine would interrupt something.
    pub fn is_busy(&self) -> bool {
        self.is_pending()
            || self.inner.last_activity.lock().unwrap().elapsed() < LINGER
            || self
                .inner
                .jobs
                .lock()
                .unwrap()
                .iter()
                .any(|j| j.is_live(STALL_GRACE))
    }

    /// True while an operation is still in flight, without the idle linger.
    pub fn is_pending(&self) -> bool {
        self.inner.pending.load(Ordering::Relaxed) > 0
    }

    /// The key to register with a push service. Created on first use.
    pub fn vapid_public_key(&self) -> Result<String> {
        wake::vapid_public(&self.inner.store.lock().unwrap().vapid()?)
    }

    /// Whether peers can wake this device.
    pub fn has_wake_target(&self) -> bool {
        self.inner.store.lock().unwrap().state.wake.is_some()
    }

    /// Stores where this device can be woken and tells every peer.
    pub fn set_wake_target(&self, url: String, p256dh: String, auth: String) -> Result<()> {
        {
            let mut store = self.inner.store.lock().unwrap();
            let vapid_pkcs8 = store.vapid()?;
            let target = WakeTarget {
                inline: self.inner.inbox_names.is_empty(),
                url,
                p256dh,
                auth,
                vapid_pkcs8,
            };
            if store.state.wake.as_ref() == Some(&target) {
                return Ok(());
            }
            store.state.wake = Some(target);
            store
                .state
                .peers
                .iter_mut()
                .for_each(|p| p.informed = false);
            store.save()?;
        }
        self.inner.greet_linked();
        self.sync();
        Ok(())
    }

    /// Reaches out to peers that still lack our current wake target, or news
    /// about the mesh.
    pub fn sync(&self) {
        let uninformed: Vec<_> = {
            let store = self.inner.store.lock().unwrap();
            store.uninformed().map(|p| p.id).collect()
        };
        for id in uninformed {
            self.inner.clone().spawn_link(id, true);
        }
        self.inner.gossip(true);
    }

    /// Dials every peer once, so the UI can show who is there right now.
    pub fn probe(&self) {
        let ids: Vec<_> = self
            .peers()
            .iter()
            .filter(|p| !p.connected)
            .map(|p| p.id)
            .collect();
        for id in ids {
            self.inner.clone().spawn_link(id, false);
        }
    }

    /// Keep links up for the open app or its background service. A desktop
    /// helps phones reconnect, but still lets idle desktop links expire.
    pub async fn watch_peers(&self, persistent: bool) {
        // The phone may change modes without restarting the endpoint. Keep
        // the advertiser's lifetime tied to the service, not to a transfer.
        let _advertiser = (persistent
            && !self.inner.config.resident
            && matches!(self.inner.config.network, Network::Internet { .. }))
        .then(|| {
            let endpoint = self.inner.endpoint.clone();
            AbortOnDropHandle::new(tokio::spawn(async move {
                let mdns = match MdnsAddressLookup::builder()
                    .discovery_cadence(Duration::from_secs(120))
                    .build(endpoint.id())
                {
                    Ok(mdns) => mdns,
                    Err(e) => return warn!("local discovery is off: {e}"),
                };
                let mut addresses = endpoint.watch_addr().stream();
                while let Some(addr) = addresses.next().await {
                    mdns.publish(&addr.into());
                }
            }))
        });
        let mut events = self.events();
        let mut watching = HashMap::new();
        loop {
            let mut peers = self.peers();
            if self.inner.config.resident {
                peers.retain(|peer| peer.kind.mobile());
            }
            watching.retain(|id, _| peers.iter().any(|p| p.id == *id));
            for peer in peers {
                watching.entry(peer.id).or_insert_with(|| {
                    let inner = self.inner.clone();
                    AbortOnDropHandle::new(tokio::spawn(inner.watch_peer(peer, persistent)))
                });
            }
            loop {
                tokio::select! {
                    _ = self.inner.shutdown.cancelled() => return,
                    _ = self.inner.network_changed.notified() => {
                        watching.clear();
                        break;
                    }
                    event = events.recv() => match event {
                        Ok(Event::PeersChanged) | Err(broadcast::error::RecvError::Lagged(_)) => break,
                        Err(broadcast::error::RecvError::Closed) => return,
                        _ => {}
                    },
                }
            }
        }
    }

    /// Handles the decrypted body of a wake-up push.
    pub fn handle_wake(&self, body: &[u8]) -> Result<()> {
        let wake: Wake = serde_json::from_slice(body)?;
        let id = wake.from.id;
        let wants_us = {
            let mut store = self.inner.store.lock().unwrap();
            let peer = store
                .peer_mut(&id)
                .context("wake-up from an unknown device")?;
            if !wake.from.is_empty() {
                peer.addr = wake.from;
            }
            peer.wake.is_some()
        };
        if let Some(payload) = wake.payload {
            self.inner.on_payload(id, payload);
            return Ok(());
        }
        debug!(peer = %id.fmt_short(), ready = wake.ready, "woken");
        let inner = self.inner.clone();
        let pending = inner.pending();
        tokio::spawn(async move {
            let _pending = pending;
            if let Err(e) = inner.link(id, false).await {
                debug!("could not reach the device that woke us: {e:#}");
                // It may be asleep again by now, so return the favour.
                if !wake.ready && wants_us {
                    inner.push_wake(id, true, Urgency::High).await;
                }
            }
        });
        Ok(())
    }

    /// Tells sleeping peers that this device is reachable again. Call after
    /// start and after resuming from suspend.
    pub fn announce_ready(&self) {
        let ids: Vec<_> = {
            let store = self.inner.store.lock().unwrap();
            let mut readied = self.inner.readied.lock().unwrap();
            store
                .state
                .peers
                .iter()
                .filter(|p| p.wake.is_some())
                .map(|p| p.id)
                .filter(|id| {
                    let due = readied.get(id).is_none_or(|t| t.elapsed() > READY_INTERVAL);
                    if due {
                        readied.insert(*id, Instant::now());
                    }
                    due
                })
                .collect()
        };
        for id in ids {
            let inner = self.inner.clone();
            tokio::spawn(async move { inner.push_wake(id, true, Urgency::Normal).await });
        }
    }

    /// The platform saw the network change; Android does not let native code
    /// notice by itself.
    pub async fn network_changed(&self) {
        self.inner.endpoint.network_change().await;
        self.inner.network_changed.notify_one();
    }
}

impl Inner {
    pub fn id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub fn emit(&self, event: Event) {
        self.check_relay();
        let _ = self.events.send(event);
    }

    pub fn touch(&self) {
        *self.last_activity.lock().unwrap() = Instant::now();
    }

    pub fn pending(self: &Arc<Self>) -> Pending {
        self.pending.fetch_add(1, Ordering::Relaxed);
        Pending(self.clone())
    }

    fn name(&self) -> String {
        let store = self.store.lock().unwrap();
        store
            .state
            .name
            .clone()
            .unwrap_or_else(|| clean_name(&self.config.default_name))
    }

    /// Our address. A new engine gets a moment to find its relay; without the
    /// internet there is none to wait for.
    pub async fn addr(&self) -> EndpointAddr {
        if matches!(self.config.network, Network::Internet { .. }) {
            let deadline = self.started + RELAY_WAIT;
            let _ = tokio::time::timeout_at(deadline, self.endpoint.online()).await;
        }
        compact(self.endpoint.addr())
    }

    fn device_info(&self, addr: EndpointAddr) -> DeviceInfo {
        let wake = self.store.lock().unwrap().state.wake.clone();
        let receives = self.receives();
        DeviceInfo {
            name: self.name(),
            kind: self.config.kind,
            version: Some(env!("CARGO_PKG_VERSION").into()),
            addr,
            wake,
            receives: Some(receives),
            mark: self.config.mark.clone(),
        }
    }

    /// For greetings: whatever address is known now, so that a phone that was
    /// just woken does not wait for its relay before it can receive.
    fn device_info_now(&self) -> DeviceInfo {
        self.device_info(compact(self.endpoint.addr()))
    }

    // Peers

    /// Host side of a pairing. Returns what to tell the other device about
    /// the mesh, unless it belongs to a different one.
    fn admit(
        &self,
        id: EndpointId,
        device: DeviceInfo,
        their_mesh: Option<&str>,
    ) -> Result<Option<MeshSync>> {
        let mut store = self.store.lock().unwrap();
        let state = &mut store.state;
        let shared = state.vouch_for_joiner(&self.secret_key, id, their_mesh);
        let peer = store.put_peer(id, device);
        store.save()?;
        let mesh = store.state.mesh_sync(self.id()).filter(|_| shared);
        drop(store);
        self.announce_paired(peer);
        Ok(mesh)
    }

    /// The other side. True if we now share a mesh with the host.
    fn join(
        &self,
        id: EndpointId,
        device: DeviceInfo,
        mesh: Option<&MeshSync>,
    ) -> Result<(Peer, bool)> {
        let mut store = self.store.lock().unwrap();
        let shared = mesh.filter(|sync| store.state.vouch_for_host(&self.secret_key, id, sync));
        let peer = store.put_peer(id, device);
        let applied = shared.map(|sync| store.state.apply(&self.secret_key, sync));
        store.save()?;
        drop(store);
        self.announce_paired(peer.clone());
        self.settle(applied.unwrap_or_default());
        Ok((peer, shared.is_some()))
    }

    fn announce_paired(&self, peer: Peer) {
        info!(peer = %peer.id.fmt_short(), name = peer.name, "paired");
        self.emit(Event::Paired(peer));
        self.emit(Event::PeersChanged);
    }

    fn remove_peer(&self, id: &EndpointId) {
        {
            let mut store = self.store.lock().unwrap();
            if !store.state.forget(id) {
                return;
            }
            store.save_logged();
        }
        self.settle(Applied {
            removed: vec![*id],
            ..Default::default()
        });
    }

    /// Tells `id` that we leave, if it shares our mesh.
    async fn say_farewell(self: Arc<Self>, id: EndpointId) -> Result<Farewell> {
        let conn = match self.link(id, true).await {
            Ok(conn) => conn,
            Err(e) if e.is::<NotPaired>() => return Ok(Farewell::Apart),
            Err(e) => return Err(e),
        };
        let farewell = {
            let state = &self.store.lock().unwrap().state;
            state
                .farewell(&self.secret_key)
                .filter(|_| state.is_member(self.id(), &id))
        };
        let Some(farewell) = farewell else {
            return Ok(Farewell::Apart);
        };
        let answer = self.request(&conn, &Msg::MeshSync(farewell)).await;
        if answer.is_err() {
            // It hangs up once it has removed us, often before it answers.
            let _ = tokio::time::timeout(LEAVE_GRACE, conn.closed()).await;
            if !is_not_paired(&conn) {
                answer?;
            }
        }
        Ok(Farewell::Heard)
    }

    /// Tells connected devices outside our mesh that we leave. The others
    /// find out when they next try to reach us.
    async fn unpair_outsiders(&self) {
        let outsiders: Vec<_> = {
            let state = &self.store.lock().unwrap().state;
            let peers = state.peers.iter().map(|p| p.id);
            peers.filter(|id| !state.is_member(self.id(), id)).collect()
        };
        let links: Vec<_> = outsiders.iter().filter_map(|id| self.live(id)).collect();
        let told = links.iter().map(|conn| self.request(conn, &Msg::Unpair));
        let _ = tokio::time::timeout(LEAVE_GRACE, join_all(told)).await;
    }

    fn cancel_jobs(&self, peer: &EndpointId) {
        self.cancel_where(|job| job.peer == *peer);
    }

    fn cancel_where(&self, wanted: impl Fn(&Job) -> bool) {
        let jobs = self.jobs.lock().unwrap().clone();
        for job in jobs.iter().filter(|job| wanted(job)) {
            job.cancel.cancel();
            if job.try_cancel_idle(self) {
                job.discard_partial(self);
            }
        }
    }

    // Mesh

    /// What `id` may know about the mesh: nothing if it is not part of it.
    fn mesh_for(&self, id: &EndpointId) -> Option<MeshSync> {
        let store = self.store.lock().unwrap();
        store
            .state
            .mesh_sync(self.id())
            .filter(|_| store.state.is_member(self.id(), id))
    }

    /// Takes over what another device knows. True if there was news.
    fn merge(&self, sync: &MeshSync) -> bool {
        let applied = {
            let mut store = self.store.lock().unwrap();
            let applied = store.state.apply(&self.secret_key, sync);
            if applied.changed {
                store.save_logged();
            }
            applied
        };
        let changed = applied.changed;
        for id in &applied.removed {
            info!(peer = %id.fmt_short(), "removed by another device");
            self.cancel_jobs(id);
        }
        self.settle(applied);
        changed
    }

    /// Brings connections and the app in line with a changed list of peers.
    fn settle(&self, applied: Applied) {
        for id in &applied.removed {
            if let Some(conn) = self.links.lock().unwrap().remove(id) {
                conn.close(proto::CLOSE_NOT_PAIRED, b"unpaired");
            }
        }
        if !applied.removed.is_empty() {
            self.emit(Event::WakeKeyChanged);
        }
        if applied.added || !applied.removed.is_empty() {
            self.emit(Event::PeersChanged);
        }
    }

    /// Notes that `peer` is up to date if `seen`, which it sent or confirmed,
    /// holds all we know by now. Returns whether it is.
    fn mark_synced(&self, id: &EndpointId, seen: &[&MeshSync]) -> bool {
        let mut store = self.store.lock().unwrap();
        let covered = store.state.is_covered(self.id(), id, seen);
        let Some(peer) = store.peer_mut(id) else {
            return true;
        };
        if covered && !peer.mesh_synced {
            peer.mesh_synced = true;
            store.save_logged();
            return true;
        }
        peer.mesh_synced
    }

    /// Passes on news about the mesh. Whoever caused them also dials devices
    /// that are not connected; for the others it is enough to tell those who
    /// are, or one change would make every device wake every phone.
    fn gossip(self: &Arc<Self>, dial: bool) {
        let unsynced = {
            let store = self.store.lock().unwrap();
            store.state.unsynced(self.id())
        };
        for id in unsynced {
            match self.live(&id) {
                Some(conn) => self.spawn_mesh_sync(conn),
                None if dial => self.clone().spawn_link(id, true),
                None => {}
            }
        }
    }

    fn spawn_mesh_sync(self: &Arc<Self>, conn: Connection) {
        let id = conn.remote_id();
        let Some(sync) = self.mesh_for(&id) else {
            return;
        };
        let (this, pending) = (self.clone(), self.pending());
        tokio::spawn(async move {
            let _pending = pending;
            match this.request(&conn, &Msg::MeshSync(sync.clone())).await {
                Ok(()) => drop(this.mark_synced(&id, &[&sync])),
                Err(e) => debug!(peer = %id.fmt_short(), "mesh news not delivered: {e:#}"),
            }
        });
    }

    /// Shows a device that refused us who vouches for us. False if it still
    /// does not want us.
    async fn introduce(&self, addr: EndpointAddr) -> Result<bool> {
        let id = addr.id;
        let vouched = {
            let store = self.store.lock().unwrap();
            store.state.vouches.iter().any(|v| v.subject == self.id())
        };
        let Some(mesh) = self.mesh_for(&id).filter(|_| vouched) else {
            return Ok(false);
        };
        let conn = tokio::time::timeout(DIAL_TIMEOUT, connect(&self.endpoint, &addr, ALPN_INTRO))
            .await??;
        let exchange = async {
            let (mut send, mut recv) = conn.open_bi().await?;
            let msg = Msg::Introduce {
                device: self.device_info_now(),
                mesh: mesh.without_members(),
            };
            proto::write_msg(&mut send, &msg).await?;
            send.finish()?;
            proto::read_msg(&mut recv).await
        };
        let reply = tokio::time::timeout(REPLY_TIMEOUT, exchange).await?;
        let refused = is_not_paired(&conn);
        conn.close(proto::CLOSE_NORMAL, b"introduced");
        match reply {
            Ok(Msg::Paired { mesh, .. }) => {
                if let Some(mesh) = mesh {
                    self.merge(&mesh);
                }
                Ok(true)
            }
            Ok(Msg::MeshSync(sync)) => {
                let store = self.store.lock().unwrap();
                let removed = sync.revocations.iter().any(|r| {
                    r.target == self.id()
                        && r.generation >= store.state.own_generation
                        && store.state.mesh_id.as_ref() == Some(&r.mesh_id)
                        && r.verify()
                });
                if removed {
                    return Ok(false);
                }
                // We were paired again since, and it will hear about that.
                bail!("it does not know yet that we are back")
            }
            Err(_) if refused => Ok(false),
            Ok(_) => bail!("unexpected message"),
            Err(e) => Err(e),
        }
    }

    async fn host_introduction(self: &Arc<Self>, conn: &Connection) -> Result<()> {
        let _pending = self.pending();
        let id = conn.remote_id();
        let work = async {
            let (mut send, mut recv) = conn.accept_bi().await?;
            let Msg::Introduce { device, mesh } = proto::read_msg(&mut recv).await? else {
                bail!("unexpected message");
            };
            // Only signed statements count until we know who this is.
            let changed = self.merge(&mesh.without_members());
            let reply = {
                let mut store = self.store.lock().unwrap();
                if store.state.is_member(self.id(), &id) {
                    let known = store.peer(&id).is_some();
                    if !known {
                        let peer = store.put_peer(id, device);
                        store.save()?;
                        info!(peer = %id.fmt_short(), name = peer.name, "introduced");
                    }
                    let mesh = store.state.mesh_sync(self.id());
                    drop(store);
                    if !known {
                        self.emit(Event::PeersChanged);
                    }
                    Msg::Paired {
                        device: self.device_info_now(),
                        mesh,
                    }
                } else {
                    let state = &store.state;
                    let revocations: Vec<_> = state
                        .revocations
                        .iter()
                        .filter(|r| r.target == id)
                        .cloned()
                        .collect();
                    if revocations.is_empty() {
                        // Before the stream goes, or it looks like a bad link.
                        conn.close(proto::CLOSE_NOT_PAIRED, b"not vouched for");
                        bail!("nobody we trust vouches for it");
                    }
                    Msg::MeshSync(MeshSync {
                        mesh_id: state.mesh_id.clone().unwrap_or_default(),
                        revocations,
                        ..Default::default()
                    })
                }
            };
            proto::write_msg(&mut send, &reply).await?;
            send.finish()?;
            Ok(changed)
        };
        let changed = tokio::time::timeout(REPLY_TIMEOUT, work).await??;
        if changed {
            self.gossip(false);
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), conn.closed()).await;
        Ok(())
    }

    fn update_peer(&self, id: &EndpointId, mut device: DeviceInfo, sent_wake: &Option<WakeTarget>) {
        let visible_change = {
            let mut store = self.store.lock().unwrap();
            let informed = store.state.wake == *sent_wake;
            let Some(peer) = store.peer_mut(id) else {
                return;
            };
            // It may not have found its relay yet; the last one is likely right.
            if device.addr.relay_urls().next().is_none() {
                let relay = peer.addr.relay_urls().next().cloned();
                device.addr.addrs.extend(relay.map(TransportAddr::Relay));
            }
            let name = clean_name(&device.name);
            let version = PeerVersion::from_greeting(device.version.as_deref());
            let visible_change = peer.name != name
                || peer.kind != device.kind
                || peer.version != version
                || peer.receives != device.receives
                || peer.mark != device.mark;
            let changed = visible_change
                || peer.addr.addrs != device.addr.addrs
                || peer.wake != device.wake
                || peer.informed != informed;
            let now = now_ms();
            if !changed
                && peer
                    .last_seen_ms
                    .is_some_and(|last| now.abs_diff(last) < 60_000)
            {
                return;
            }
            peer.last_seen_ms = Some(now);
            peer.name = name;
            peer.kind = device.kind;
            peer.version = version;
            peer.addr = EndpointAddr {
                id: *id,
                addrs: device.addr.addrs,
            };
            peer.wake = device.wake;
            peer.informed = informed;
            peer.receives = device.receives;
            peer.mark = device.mark;
            store.save_logged();
            visible_change
        };
        if visible_change {
            self.batteries.recheck();
            self.players.recheck();
            self.emit(Event::PeersChanged);
        }
    }

    // Connections

    async fn pairing_handshake(
        &self,
        addr: &EndpointAddr,
        isolate: bool,
    ) -> Result<(Connection, LocalDial), ConnectError> {
        // iroh combines known routes, even when given just one address.
        // If Initials arrive together or the host doesn't use Retry, give
        // each direct address its own socket, one at a time. Two seconds
        // each fits a full invitation in the remaining 17 seconds.
        if isolate {
            for &ip in addr.ip_addrs().take(MAX_DIRECT_ADDRS) {
                let Ok((socket, cleanup)) = self.direct_socket().await else {
                    break;
                };
                let target = EndpointAddr::from_parts(addr.id, [TransportAddr::Ip(ip)]);
                let dial = socket.connect(target, ALPN_PAIR);
                match tokio::time::timeout(ROUTE_DIAL_TIMEOUT, dial).await {
                    Ok(Ok(conn)) => return Ok((conn, cleanup)),
                    Ok(Err(e)) if proto::incompatible(&e) => return Err(e),
                    _ => {}
                }
            }
        }
        let conn = connect(&self.endpoint, addr, ALPN_PAIR).await?;
        Ok((conn, LocalDial(None)))
    }

    async fn connect_pairing(&self, addr: &EndpointAddr) -> Result<(Connection, LocalDial)> {
        // A host that accepts the first QUIC Initial can get stuck on a
        // one-way path. Give a fresh connection ID a chance without cutting
        // short a slow handshake. Only the winner gets the pairing secret.
        let mut attempts = futures_util::stream::FuturesUnordered::new();
        attempts.push(self.pairing_handshake(addr, false));
        let mut isolate = addr.ip_addrs().nth(1).is_some();
        let mut delay = PAIR_RETRY_AFTER;
        let deadline = tokio::time::Instant::now() + LINK_TIMEOUT;
        loop {
            tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => break,
                _ = tokio::time::sleep_until(deadline) => {
                    warn!(peer = %addr.id.fmt_short(), "pairing connect timed out");
                    break;
                }
                Some(result) = attempts.next() => match result {
                    Ok(conn) => return Ok(conn),
                    Err(e) if proto::incompatible(&e) => bail!(proto::UPDATE_BOTH),
                    Err(e) => {
                        warn!(peer = %addr.id.fmt_short(), "pairing connect failed: {e:#}");
                        delay = Duration::from_secs(1);
                    }
                },
                _ = tokio::time::sleep(delay), if attempts.len() < 2 => {
                    let direct = !attempts.is_empty() && std::mem::take(&mut isolate);
                    attempts.push(self.pairing_handshake(addr, direct));
                    delay = PAIR_RETRY_AFTER;
                }
            }
        }
        bail!(
            "Could not reach the other device. Keep its code on screen and check that both devices are online"
        )
    }

    async fn accept_loop(self: Arc<Self>) {
        while let Some(incoming) = self.endpoint.accept().await {
            // iroh sends the same Initial over every known path. Accepting the
            // first copy pins the handshake to its path, even if replies never
            // make it back. QUIC Retry costs a round trip, but only a path
            // that works both ways can answer it.
            if !incoming.remote_addr_validated() {
                let _ = incoming.retry();
                continue;
            }
            let this = self.clone();
            tokio::spawn(async move {
                let Ok(conn) = incoming.await else { return };
                if conn.alpn() == proto::ALPN_ONCE {
                    if let Err(e) = this.receive_once(&conn).await {
                        debug!("one-time transfer stopped: {e:#}");
                    }
                } else if conn.alpn() == ALPN_PAIR {
                    if let Err(e) = this.host_pairing(&conn).await {
                        warn!(peer = %conn.remote_id().fmt_short(), "pairing refused: {e:#}");
                        conn.close(proto::CLOSE_NOT_PAIRED, b"refused");
                    }
                } else if conn.alpn() == ALPN_INTRO {
                    if let Err(e) = this.host_introduction(&conn).await {
                        debug!("introduction refused: {e:#}");
                        conn.close(proto::CLOSE_NOT_PAIRED, b"refused");
                    }
                } else if this.store.lock().unwrap().peer(&conn.remote_id()).is_some() {
                    // A stored list lets a sender queue while offline. Only a
                    // fresh greeting can make this connection available to senders.
                    if let Ok(Ok((send, recv))) =
                        tokio::time::timeout(REPLY_TIMEOUT, conn.accept_bi()).await
                        && let Err(e) = this.serve(&conn, send, recv, true).await
                    {
                        debug!("greeting failed: {e:#}");
                    }
                } else {
                    conn.close(proto::CLOSE_NOT_PAIRED, b"not paired");
                }
            });
        }
    }

    async fn host_pairing(self: &Arc<Self>, conn: &Connection) -> Result<()> {
        let _pending = self.pending();
        let work = async {
            let (mut send, mut recv) = conn.accept_bi().await?;
            let Msg::Pair {
                secret,
                device,
                mesh_id,
            } = proto::read_msg(&mut recv).await?
            else {
                bail!("unexpected message");
            };
            let offered = HEXLOWER.decode(secret.as_bytes())?;
            // Fetched first: taking the secret must be the last thing that
            // can fail, or a hiccup would burn the code on screen.
            let me = self.device_info(self.addr().await);
            {
                let mut expected = self.pairing_secret.lock().unwrap();
                match *expected {
                    Some(e) if constant_time_eq(&e, &offered) => *expected = None,
                    _ => bail!("wrong or expired code"),
                }
            }
            let id = conn.remote_id();
            let mesh = self.admit(id, device, mesh_id.as_deref())?;
            let reply = Msg::Paired {
                device: me,
                mesh: mesh.clone(),
            };
            proto::write_msg(&mut send, &reply).await?;
            anyhow::Ok((send, recv, mesh))
        };
        let (mut send, mut recv, ours) = tokio::time::timeout(REPLY_TIMEOUT, work).await??;
        let answer = async {
            if let Some(ours) = &ours
                && let Msg::MeshSync(theirs) = proto::read_msg(&mut recv).await?
            {
                self.merge(&theirs);
                self.mark_synced(&conn.remote_id(), &[ours, &theirs]);
                proto::write_msg(&mut send, &Msg::Ack).await?;
            }
            send.finish()?;
            conn.closed().await;
            anyhow::Ok(())
        };
        // The pairing stands without it.
        let _ = tokio::time::timeout(Duration::from_secs(3), answer).await;
        // Only now, so that the new device already knows whoever dials it.
        self.gossip(true);
        Ok(())
    }

    pub fn live(&self, id: &EndpointId) -> Option<Connection> {
        self.links
            .lock()
            .unwrap()
            .get(id)
            .filter(|c| c.close_reason().is_none())
            .cloned()
    }

    /// Whether links to `id` close when idle: both are computers.
    pub fn expire_idle(&self, id: EndpointId) -> bool {
        // Phones manage their own connection lifetime according to their mode.
        self.config.resident
            && self
                .store
                .lock()
                .unwrap()
                .peer(&id)
                .is_none_or(|p| !p.kind.mobile())
    }

    /// Serves a connection to a paired device until it closes.
    fn adopt(self: &Arc<Self>, conn: Connection, direct: Option<Endpoint>, told: BTreeSet<String>) {
        let id = conn.remote_id();
        let expire_idle = self.expire_idle(id);
        debug!(peer = %id.fmt_short(), "linked");
        self.batteries.forget(&id);
        self.players.forget(&id);
        {
            let mut links = self.links.lock().unwrap();
            links.insert(id, conn.clone());
            // A change during the handshake reached only the older links.
            if self.receives() != told {
                self.greet_link(&conn);
            }
        }
        self.catch_up_clipboard(&conn);
        self.wakes.lock().unwrap().remove(&id);
        self.touch();
        let _ = self.linked.send(id);
        self.emit(Event::PeersChanged);

        let this = self.clone();
        tokio::spawn(async move {
            let mut idle_since = Instant::now();
            let mut battery = std::pin::pin!(this.share_battery(&conn));
            let mut media = std::pin::pin!(this.share_media(&conn));
            loop {
                tokio::select! {
                    _ = this.shutdown.cancelled() => break,
                    _ = &mut battery => break,
                    _ = &mut media => break,
                    stream = conn.accept_bi() => match stream {
                        Ok((send, recv)) => {
                            idle_since = Instant::now();
                            let this = this.clone();
                            let conn = conn.clone();
                            tokio::spawn(async move {
                                if let Err(e) = this.serve(&conn, send, recv, false).await {
                                    debug!(peer = %conn.remote_id().fmt_short(), "stream ended: {e:#}");
                                }
                            });
                        }
                        Err(e) => {
                            debug!(peer = %id.fmt_short(), "link closed: {e}");
                            break;
                        }
                    },
                    _ = tokio::time::sleep(IDLE_LINK / 2), if expire_idle => {
                        if this.is_transferring(&id) || this.is_playing(&id) {
                            idle_since = Instant::now();
                        } else if idle_since.elapsed() > IDLE_LINK
                            && this.pending.load(Ordering::Relaxed) == 0
                        {
                            conn.close(proto::CLOSE_NORMAL, b"idle");
                        }
                    }
                }
            }
            if let Some(endpoint) = direct {
                endpoint.close().await;
            }
            this.forget_link(&conn);
        });
    }

    async fn serve(
        self: &Arc<Self>,
        conn: &Connection,
        mut send: SendStream,
        mut recv: RecvStream,
        new_link: bool,
    ) -> Result<()> {
        let id = conn.remote_id();
        let first = tokio::time::timeout(REPLY_TIMEOUT * 2, proto::read_msg(&mut recv)).await??;
        // The peer may have been removed while the connection was open.
        if self.store.lock().unwrap().peer(&id).is_none() {
            conn.close(proto::CLOSE_NOT_PAIRED, b"not paired");
            return Ok(());
        }
        if new_link && !matches!(&first, Msg::Hello { .. }) {
            return refuse(&mut send).await;
        }
        match first {
            Msg::Hello {
                device,
                mesh: theirs,
            } => {
                let changed = theirs.as_ref().is_some_and(|m| self.merge(m));
                let me = self.device_info_now();
                let sent = me.wake.clone();
                let told = me.receives.clone().unwrap_or_default();
                let ours = if new_link || theirs.is_some() {
                    self.mesh_for(&id)
                } else {
                    None
                };
                let hello = Msg::Hello {
                    device: me,
                    mesh: ours.clone(),
                };
                proto::write_msg(&mut send, &hello).await?;
                send.finish()?;
                self.update_peer(&id, device, &sent);
                if new_link {
                    self.adopt(conn.clone(), None, told);
                }
                if let Some(ours) = ours
                    && let Ok(Ok(None)) = tokio::time::timeout(REPLY_TIMEOUT, send.stopped()).await
                {
                    let seen: Vec<_> = theirs.iter().chain([&ours]).collect();
                    self.mark_synced(&id, &seen);
                }
                if changed {
                    self.gossip(false);
                }
            }
            Msg::MeshSync(theirs) => {
                let changed = self.merge(&theirs);
                // Fails if the news is that this peer left. Others still have
                // to hear it.
                let answered = acknowledge(&mut send).await;
                let synced = self.mark_synced(&id, &[&theirs]);
                if changed {
                    self.gossip(false);
                } else if !synced {
                    // It lacks something that we could not deliver earlier.
                    self.spawn_mesh_sync(conn.clone());
                }
                answered?;
            }
            Msg::Data(data) => self.receive_data(conn, send, recv, data).await?,
            Msg::Offer(_) | Msg::Unknown => return refuse(&mut send).await,
            Msg::Unpair => self.remove_peer(&id),
            _ => bail!("unexpected message"),
        }
        Ok(())
    }

    async fn watch_peer(self: Arc<Self>, peer: Peer, persistent: bool) {
        // A transient list view only needs one probe for a sleeping phone.
        // In persistent mode either phone can lose a link without changing
        // networks. Recover it, but never send a push just to check presence.
        if peer.kind.mobile() && !persistent {
            let _ = self.link(peer.id, false).await;
            return;
        }
        let max_retry = Duration::from_secs(if persistent { 600 } else { 60 });
        let mut retry = Duration::from_secs(2);
        if self.config.resident {
            // On asymmetric routes the phone may only be reachable from
            // here. Give its own dial a head start to avoid duplicate links.
            tokio::select! {
                _ = self.until_linked(peer.id) => {}
                _ = tokio::time::sleep(retry) => {}
            }
        }
        loop {
            match self.link(peer.id, false).await {
                Ok(conn) => {
                    tokio::select! {
                        _ = conn.closed() => {}
                        _ = self.replaced(&conn) => continue,
                    }
                    retry = Duration::from_secs(2);
                }
                Err(e) if e.is::<NotPaired>() => return,
                Err(_) if persistent => retry = retry.max(Duration::from_secs(30)),
                Err(_) => {}
            }
            tokio::select! {
                _ = self.until_linked(peer.id) => {}
                _ = tokio::time::sleep(retry) => {}
            }
            retry = (retry * 2).min(max_retry);
        }
    }

    /// Returns a connection to `id`: the current one, one we dial, or one the
    /// peer opens because `wake` pushed it awake. Concurrent callers coalesce
    /// onto a single in-flight attempt instead of stacking timeouts.
    pub async fn link(self: &Arc<Self>, id: EndpointId, wake: bool) -> Result<Connection> {
        loop {
            if let Some(conn) = self.live(&id) {
                return Ok(conn);
            }
            // The sender lives only in the dialing task. If it is cancelled,
            // a waiter takes over instead of waiting on an abandoned dial.
            let (leader, mut rx) = {
                let mut dialing = self.dialing.lock().unwrap();
                dialing.retain(|_, dial| dial.result.has_changed().is_ok());
                if let Some(dial) = dialing.get(&id) {
                    if wake {
                        dial.wake.notify_one();
                    }
                    (None, dial.result.clone())
                } else {
                    let (tx, result) = watch::channel(None);
                    let notify = Arc::new(Notify::new());
                    dialing.insert(
                        id,
                        DialInFlight {
                            result: result.clone(),
                            wake: notify.clone(),
                        },
                    );
                    (Some((tx, notify)), result)
                }
            };
            if let Some((tx, notify)) = leader {
                let result = self.run_link(id, wake, notify).await;
                let outcome = match &result {
                    Ok(conn) => LinkOutcome::Connected(conn.clone()),
                    Err(e) if e.is::<NotPaired>() => LinkOutcome::NotPaired,
                    Err(e) => LinkOutcome::Failed(format!("{e:#}")),
                };
                self.dialing.lock().unwrap().remove(&id);
                tx.send_replace(Some(outcome));
                return result;
            }
            if let Ok(result) = rx.wait_for(Option::is_some).await {
                match result.as_ref().unwrap() {
                    LinkOutcome::Connected(conn) if conn.close_reason().is_none() => {
                        return Ok(conn.clone());
                    }
                    LinkOutcome::Connected(_) => continue,
                    LinkOutcome::NotPaired => return Err(NotPaired.into()),
                    LinkOutcome::Failed(msg) => return Err(anyhow!("{msg}")),
                }
            }
        }
    }

    async fn run_link(
        self: &Arc<Self>,
        id: EndpointId,
        initial_wake: bool,
        wake_notify: Arc<Notify>,
    ) -> Result<Connection> {
        let mut linked = self.linked.subscribe();
        if let Some(conn) = self.live(&id) {
            return Ok(conn);
        }
        let (can_wake, mobile_peer) = {
            let store = self.store.lock().unwrap();
            let peer = store.peer(&id).ok_or(NotPaired)?;
            (peer.wake.is_some(), peer.kind.mobile())
        };
        let inbound = async {
            loop {
                match linked.recv().await {
                    Ok(who) if who == id => {
                        if let Some(conn) = self.live(&id) {
                            return conn;
                        }
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
                }
            }
        };
        let dial = async {
            let mut first_mobile_attempt =
                !self.config.resident && matches!(self.config.network, Network::Internet { .. });
            loop {
                let addr = {
                    let store = self.store.lock().unwrap();
                    store.peer(&id).ok_or(NotPaired)?.addr.clone()
                };
                // Give iroh direct addresses immediately on a likely shared
                // network. Elsewhere, stale private routes can stall the handshake.
                let first = std::mem::take(&mut first_mobile_attempt);
                let relay_first = first
                    && addr.relay_urls().next().is_some()
                    && lan_only(&self.endpoint.addr(), &addr).is_empty();
                let attempt = if relay_first {
                    self.dial_at(relay_only(&addr), RELAY_DIAL_TIMEOUT).await
                } else if first {
                    self.dial_at(addr.clone(), LAN_DIAL_TIMEOUT).await
                } else {
                    self.dial_at(addr.clone(), DIAL_TIMEOUT).await
                };
                match attempt {
                    Ok(conn) => return Ok(conn),
                    Err(e) if e.is::<NotPaired>() => return Err(e),
                    Err(e) => {
                        debug!(peer = %id.fmt_short(), "dial failed: {e:#}");
                    }
                }
                if first {
                    // Android may have acquired the Wi-Fi address during the first try.
                    let local = lan_only(&self.endpoint.addr(), &addr);
                    if !local.is_empty() {
                        match tokio::time::timeout(LAN_DIAL_TIMEOUT, self.dial_local(local)).await {
                            Ok(Ok(conn)) => return Ok(conn),
                            Ok(Err(e)) => {
                                debug!(peer = %id.fmt_short(), "local retry failed: {e:#}")
                            }
                            Err(_) => debug!(peer = %id.fmt_short(), "local retry timed out"),
                        }
                    }
                }
                if !relay_first {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        };
        let scout = async {
            if matches!(self.config.network, Network::Internet { .. }) {
                // On resident daemons the known address is usually right; on
                // mobile clients wait past the relay-first attempt so mDNS IPs
                // never race the handshake.
                let delay = if self.config.resident {
                    SCOUT_AFTER
                } else {
                    RELAY_DIAL_TIMEOUT
                };
                tokio::time::sleep(delay).await;
                match self.scout(id).await {
                    Ok(conn) => return conn,
                    Err(e) => debug!("local search is off: {e:#}"),
                }
            }
            std::future::pending().await
        };
        let direct = async {
            tokio::time::sleep(if self.config.resident {
                LAN_DIAL_TIMEOUT
            } else {
                RELAY_DIAL_TIMEOUT
            })
            .await;
            let addr = self.store.lock().unwrap().peer(&id).map(|p| p.addr.clone());
            if let Some(addr) = addr
                && let Some(conn) = self.dial_each(&addr).await
            {
                return conn;
            }
            std::future::pending().await
        };
        let push = async {
            for pause in [1, 3, 9] {
                if self.push_wake(id, false, Urgency::High).await {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(pause)).await;
            }
            std::future::pending::<()>().await
        };
        // Desktop discovery already listens for mobile devices. Save fast
        // scans and wake-ups for a delivery, even if it joins a passive dial.
        let mut delivery = initial_wake;
        let timeout = tokio::time::sleep(if delivery && can_wake {
            WAKE_TIMEOUT
        } else {
            LINK_TIMEOUT
        });
        tokio::pin!(dial, scout, direct, inbound, push, timeout);
        loop {
            tokio::select! {
                conn = &mut inbound => return Ok(conn),
                conn = &mut dial => return conn,
                conn = &mut scout, if delivery || !self.config.resident || !mobile_peer => return Ok(conn),
                conn = &mut direct, if delivery => return Ok(conn),
                _ = &mut push, if delivery && can_wake => unreachable!(),
                // A transfer can join a probe which didn't need to wake the phone.
                _ = wake_notify.notified(), if !delivery => {
                    delivery = true;
                    let limit = if can_wake { WAKE_TIMEOUT } else { LINK_TIMEOUT };
                    timeout.as_mut().reset(tokio::time::Instant::now() + limit);
                }
                _ = &mut timeout => bail!("not reachable"),
            }
        }
    }

    /// A peer without QUIC Retry stays on whichever route reaches it first,
    /// even a one-way one, and redialing over all of them changes nothing.
    /// Tries each direct address once, on a socket that knows no other.
    async fn dial_each(self: &Arc<Self>, addr: &EndpointAddr) -> Option<Connection> {
        let id = addr.id;
        addr.ip_addrs().nth(1)?;
        for &ip in addr.ip_addrs().take(MAX_DIRECT_ADDRS) {
            let route = EndpointAddr::from_parts(id, [TransportAddr::Ip(ip)]);
            match tokio::time::timeout(ROUTE_DIAL_TIMEOUT, self.dial_local(route)).await {
                Ok(Ok(conn)) => return Some(conn),
                Ok(Err(e)) => debug!(peer = %id.fmt_short(), "direct route failed: {e:#}"),
                Err(_) => debug!(peer = %id.fmt_short(), "direct route timed out"),
            }
        }
        None
    }

    /// Asks the local network where `id` is until it answers. A daemon hardly
    /// ever asks otherwise, so this finds a peer that got a new address while
    /// there is no internet to look it up.
    async fn scout(self: &Arc<Self>, id: EndpointId) -> Result<Connection> {
        let mdns = MdnsAddressLookup::builder()
            .advertise(false)
            .discovery_cadence(Duration::from_secs(if self.config.kind.mobile() {
                4
            } else {
                1
            }))
            .build(self.endpoint.id())?;
        let mut found = mdns.subscribe().await;
        while let Some(event) = found.next().await {
            if let DiscoveryEvent::Discovered { endpoint_info, .. } = event
                && endpoint_info.endpoint_id == id
            {
                // It listens on another port after a restart, so the routes
                // to try one by one are these, not the ones we remember.
                let addr = endpoint_info.to_endpoint_addr();
                let each = async {
                    tokio::time::sleep(LAN_DIAL_TIMEOUT).await;
                    self.dial_each(&addr).await.context("no direct route")
                };
                let all = self.dial_at(addr.clone(), DIAL_TIMEOUT);
                if let Ok((conn, _)) = select_ok([all.boxed(), each.boxed()]).await {
                    return Ok(conn);
                }
            }
        }
        bail!("search ended")
    }

    /// Reusing the same endpoint also reuses its selected path, even if a new
    /// address is supplied. A fresh, outgoing-only socket can bypass a stuck
    /// path without resetting any other transfers or registering a second relay.
    async fn direct_socket(&self) -> Result<(Endpoint, LocalDial)> {
        let direct = Endpoint::builder(presets::Minimal)
            .secret_key(self.secret_key.clone())
            .relay_mode(RelayMode::Disabled)
            .portmapper_config(PortmapperConfig::Disabled)
            .bind()
            .await?;
        Ok((direct.clone(), LocalDial(Some(direct))))
    }

    async fn dial_local(self: &Arc<Self>, addr: EndpointAddr) -> Result<Connection> {
        let (direct, mut cleanup) = self.direct_socket().await?;
        let conn = connect(&direct, &addr, ALPN_LINK).await?;
        self.greet_new(&conn, &mut cleanup.0).await?;
        info!(peer = %conn.remote_id().fmt_short(), "reconnected directly");
        Ok(conn)
    }

    async fn greet_new(
        self: &Arc<Self>,
        conn: &Connection,
        direct: &mut Option<Endpoint>,
    ) -> Result<()> {
        let me = self.device_info_now();
        let told = me.receives.clone().unwrap_or_default();
        self.greet(conn, true, me).await?;
        self.adopt(conn.clone(), direct.take(), told);
        Ok(())
    }

    async fn dial_at(
        self: &Arc<Self>,
        addr: EndpointAddr,
        timeout: Duration,
    ) -> Result<Connection> {
        let id = addr.id;
        let mut introduced = false;
        loop {
            let dial = connect(&self.endpoint, &addr, ALPN_LINK);
            let conn = tokio::time::timeout(timeout, dial)
                .await?
                .inspect_err(|error| {
                    if proto::incompatible(error) && self.live(&id).is_none() {
                        let mut store = self.store.lock().unwrap();
                        if let Some(peer) = store.peer_mut(&id)
                            && peer.version != PeerVersion::Incompatible
                        {
                            peer.version = PeerVersion::Incompatible;
                            store.save_logged();
                            drop(store);
                            self.emit(Event::PeersChanged);
                        }
                    }
                })?;
            let Err(e) = self.greet_new(&conn, &mut None).await else {
                return Ok(conn);
            };
            if !is_not_paired(&conn) {
                conn.close(proto::CLOSE_NORMAL, b"no greeting");
                return Err(e);
            }
            // It may just not have heard of us yet.
            if introduced || !self.introduce(addr.clone()).await? {
                self.remove_peer(&id);
                return Err(NotPaired.into());
            }
            introduced = true;
        }
    }

    /// Swaps names, addresses, wake targets, and news that one side missed.
    async fn greet(
        self: &Arc<Self>,
        conn: &Connection,
        new_link: bool,
        me: DeviceInfo,
    ) -> Result<()> {
        let id = conn.remote_id();
        let work = async {
            let sent = me.wake.clone();
            let ours = if new_link { self.mesh_for(&id) } else { None };
            let hello = Msg::Hello {
                device: me,
                mesh: ours.clone(),
            };
            let (mut send, mut recv) = conn.open_bi().await?;
            proto::write_msg(&mut send, &hello).await?;
            send.finish()?;
            let Msg::Hello {
                device,
                mesh: theirs,
            } = proto::read_msg(&mut recv).await?
            else {
                bail!("unexpected message");
            };
            self.update_peer(&id, device, &sent);
            let changed = theirs.as_ref().is_some_and(|m| self.merge(m));
            if ours.is_some() || theirs.is_some() {
                let seen: Vec<_> = ours.iter().chain(&theirs).collect();
                self.mark_synced(&id, &seen);
            }
            if changed {
                self.gossip(false);
            }
            // Letting go before the end looks as if we had not read it, and
            // the peer would tell us everything again.
            let _ = recv.read_to_end(0).await;
            Ok(())
        };
        tokio::time::timeout(REPLY_TIMEOUT, work).await?
    }

    /// Serialize changes to the list and the feature switches with link
    /// adoption. Either this change or adoption tells a new link, never both.
    pub(crate) fn change_receives<T>(self: &Arc<Self>, change: impl FnOnce() -> T) -> T {
        let links = self.links.lock().unwrap();
        if links.is_empty() {
            return change();
        }
        let before = self.receives();
        let result = change();
        if self.receives() != before {
            for conn in links.values() {
                self.greet_link(conn);
            }
        }
        result
    }

    fn greet_link(self: &Arc<Self>, conn: &Connection) {
        let (this, conn) = (self.clone(), conn.clone());
        tokio::spawn(async move {
            let _ = this.greet(&conn, false, this.device_info_now()).await;
        });
    }

    /// Only contact peers already connected, without a dial or a wake-up.
    pub(crate) fn greet_linked(self: &Arc<Self>) {
        for conn in self.links.lock().unwrap().values() {
            self.greet_link(conn);
        }
    }

    pub fn spawn_link(self: Arc<Self>, id: EndpointId, wake: bool) {
        let pending = self.pending();
        tokio::spawn(async move {
            let _pending = pending;
            if let Err(e) = self.link(id, wake).await {
                debug!(peer = %id.fmt_short(), "no link: {e:#}");
            }
        });
    }

    /// Returns false when it is worth trying again soon.
    async fn push_wake(&self, id: EndpointId, ready: bool, urgency: Urgency) -> bool {
        if !ready {
            let mut wakes = self.wakes.lock().unwrap();
            let now = Instant::now();
            let next = match wakes.get(&id) {
                Some((at, gap)) if now.duration_since(*at) < *gap => return true,
                Some((_, gap)) => (*gap * 4).min(WAKE_REPEAT_MAX),
                None => WAKE_REPEAT_MIN,
            };
            wakes.insert(id, (now, next));
        }
        let body = serde_json::to_vec(&Wake {
            from: self.addr().await,
            ready,
            payload: None,
        })
        .expect("addresses always serialise");
        let result = self.push_body(id, &body, urgency, TOPIC_WAKE).await;
        if !ready && result != Some(PushResult::Sent) {
            self.wakes.lock().unwrap().remove(&id);
        }
        result.is_some()
    }

    /// None means a temporary failure. A gone subscription should not be
    /// retried, but it did not deliver a clipboard or notification either.
    pub async fn push_body(
        &self,
        id: EndpointId,
        body: &[u8],
        urgency: Urgency,
        topic: &str,
    ) -> Option<PushResult> {
        let target = {
            let store = self.store.lock().unwrap();
            store.peer(&id).and_then(|p| p.wake.clone())
        };
        let Some(target) = target else {
            return Some(PushResult::Gone);
        };
        match wake::push(&self.http, &target, body, urgency, topic).await {
            Ok(PushResult::Sent) => {
                debug!(peer = %id.fmt_short(), topic, "push sent");
                Some(PushResult::Sent)
            }
            Ok(PushResult::Gone) => {
                info!(peer = %id.fmt_short(), "wake-up address expired");
                let mut store = self.store.lock().unwrap();
                if let Some(peer) = store.peer_mut(&id)
                    && peer.wake.as_ref() == Some(&target)
                {
                    peer.wake = None;
                    store.save_logged();
                }
                Some(PushResult::Gone)
            }
            Err(e) => {
                warn!(peer = %id.fmt_short(), topic, "push failed: {e:#}");
                None
            }
        }
    }

    /// Resolves when `id` connects, for transfers that wait for it.
    pub async fn until_linked(&self, id: EndpointId) {
        let mut linked = self.linked.subscribe();
        if self.live(&id).is_some() {
            return;
        }
        loop {
            match linked.recv().await {
                Ok(who) if who == id => return,
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
        std::future::pending().await
    }

    /// Resolves when the peer has made a newer link than `conn`.
    pub async fn replaced(&self, conn: &Connection) {
        let id = conn.remote_id();
        let mut linked = self.linked.subscribe();
        loop {
            if self
                .live(&id)
                .is_some_and(|c| c.stable_id() != conn.stable_id())
            {
                return;
            }
            if let Err(broadcast::error::RecvError::Closed) = linked.recv().await {
                std::future::pending().await
            }
        }
    }

    pub fn is_transferring(&self, peer: &EndpointId) -> bool {
        let jobs = self.jobs.lock().unwrap();
        jobs.iter()
            .any(|j| j.peer == *peer && j.is_live(STALL_GRACE))
    }

    pub fn drop_link(&self, conn: &Connection) {
        conn.close(proto::CLOSE_NORMAL, b"stalled");
        self.forget_link(conn);
    }

    fn forget_link(&self, conn: &Connection) {
        let mut links = self.links.lock().unwrap();
        if links
            .get(&conn.remote_id())
            .is_some_and(|c| c.stable_id() == conn.stable_id())
        {
            let id = conn.remote_id();
            links.remove(&id);
            if !self.shutdown.is_cancelled() {
                let mut store = self.store.lock().unwrap();
                if let Some(peer) = store.peer_mut(&id) {
                    peer.last_seen_ms = Some(now_ms());
                    store.save_logged();
                }
            }
            drop(links);
            self.emit(Event::PeersChanged);
        }
    }

    // Queue

    pub fn enqueue(
        self: &Arc<Self>,
        peer: EndpointId,
        id: String,
        sources: Vec<Source>,
        text: Option<String>,
        once: Option<crate::once::Destination>,
        data: Option<Data>,
    ) -> Result<String> {
        let name = if once.is_some() {
            "Guest".to_owned()
        } else if let Some(item) = &data {
            self.check_data_target(peer, &item.capability)?
        } else {
            let content = text.as_ref().map_or(content::FILE, |_| content::TEXT);
            self.check_takes(&[peer], content)?;
            self.peer_name(&peer).context("this device is not paired")?
        };
        let spool = spool_dir(&self.config.data_dir);
        let spooled_ms = sources
            .iter()
            .any(|s| {
                s.path
                    .as_ref()
                    .is_some_and(|p| crate::transfer::spool_entry(&spool, p).is_some())
            })
            .then(now_ms);
        let job = Job::outgoing(id.clone(), peer, name, sources, text, once, data);
        if let Some(ms) = spooled_ms {
            job.mark_spooled(ms);
        }
        self.add_job(job.clone());
        if let Err(error) = self.persist_queue() {
            self.jobs.lock().unwrap().retain(|j| !Arc::ptr_eq(j, &job));
            self.save_queue();
            return Err(error);
        }
        self.emit(Event::Transfer(job.snapshot()));
        tokio::spawn(self.clone().run_outgoing(job));
        Ok(id)
    }

    fn resume(&self, queued: Queued) -> Option<Arc<Job>> {
        let name = if queued.once.is_some() {
            "Guest".to_owned()
        } else {
            self.store.lock().unwrap().peer(&queued.peer)?.name.clone()
        };
        let names = || match &queued.data {
            Some(item) => vec![item.capability.clone()],
            None => crate::transfer::top_level(queued.files.iter().map(|f| f.name.as_str())),
        };
        let spool = spool_dir(&self.config.data_dir);
        let has_spooled = queued.files.iter().any(|f| {
            let path = if f.path.starts_with("spool") {
                self.config.data_dir.join(&f.path)
            } else {
                f.path.clone()
            };
            crate::transfer::spool_entry(&spool, &path).is_some()
        });
        let spooled_ms = has_spooled.then(|| queued.spooled_ms.unwrap_or_else(now_ms));
        if queued.once.is_none()
            && spooled_ms.is_some_and(|at| crate::transfer::spool_expired(at, now_ms()))
        {
            if !queued.files.is_empty() {
                let error = crate::transfer::spool_expired_error(&name);
                self.add_job(Job::from_failure(FailedSend {
                    id: queued.id,
                    peer: queued.peer,
                    peer_name: name,
                    names: names(),
                    file_count: queued.files.len(),
                    error,
                }));
            }
            return None;
        }
        let sources: Result<Vec<_>> = queued
            .files
            .iter()
            .map(|f| {
                let path = if f.path.starts_with("spool") {
                    self.config.data_dir.join(&f.path)
                } else {
                    f.path.clone()
                };
                let source = Source::open(&path, f.name.clone())?;
                if let Some(version) = &f.version {
                    version.check(&source.version, &f.name)?;
                }
                Ok(source)
            })
            .collect();
        let job = match sources {
            Ok(files) => {
                let job = Job::outgoing(
                    queued.id,
                    queued.peer,
                    name,
                    files,
                    queued.text,
                    queued.once,
                    queued.data,
                );
                if let Some(ms) = spooled_ms {
                    job.mark_spooled(ms);
                }
                job
            }
            Err(e) => {
                self.add_job(Job::from_failure(FailedSend {
                    id: queued.id,
                    peer: queued.peer,
                    peer_name: name,
                    names: names(),
                    file_count: queued.files.len(),
                    error: format!("{e:#}"),
                }));
                return None;
            }
        };
        self.add_job(job.clone());
        Some(job)
    }

    pub fn add_job(&self, job: Arc<Job>) {
        Self::insert_job(&mut self.jobs.lock().unwrap(), job);
    }

    pub(crate) fn insert_job(jobs: &mut Vec<Arc<Job>>, job: Arc<Job>) {
        // Keep recent history, never forget something unfinished.
        while jobs.len() >= 50 {
            match jobs.iter().position(|j| j.snapshot().phase.is_final()) {
                Some(oldest) => drop(jobs.remove(oldest)),
                None => break,
            }
        }
        jobs.push(job);
    }

    pub fn save_queue(&self) {
        if let Err(e) = self.persist_queue() {
            tracing::error!("could not save queue: {e:#}");
        }
    }

    fn persist_queue(&self) -> Result<()> {
        let jobs = self.jobs.lock().unwrap();
        let mut store = self.store.lock().unwrap();
        let mut failures = Vec::new();
        store.state.queue = jobs
            .iter()
            .filter_map(|job| job.queued(&mut failures))
            .map(|mut job| {
                // iOS can relocate the app container between launches.
                for file in &mut job.files {
                    if let Ok(path) = file.path.strip_prefix(&self.config.data_dir)
                        && path.starts_with("spool")
                    {
                        file.path = path.to_owned();
                    }
                }
                job
            })
            .collect();
        store.state.failed_sends = failures;
        drop(jobs);
        store.save()
    }
}

/// Whether anything waits for delivery, without starting an engine.
pub fn queued_for_anyone(data_dir: &Path) -> bool {
    Store::open(data_dir).is_ok_and(|s| !s.state.queue.is_empty())
}

/// Whether an engine has something to deliver or announce.
pub fn needs_sync(data_dir: &Path) -> bool {
    Store::open(data_dir).is_ok_and(|s| {
        !s.state.queue.is_empty()
            || s.uninformed().next().is_some()
            || s.state.mesh_id.is_some()
                && load_or_create_key(data_dir)
                    .is_ok_and(|key| !s.state.unsynced(key.public()).is_empty())
    })
}

/// Whether a wake-up body only says that the sender is reachable again.
pub fn wake_is_ready_notice(body: &[u8]) -> bool {
    serde_json::from_slice::<Wake>(body).is_ok_and(|w| w.ready && w.payload.is_none())
}

pub(crate) fn spool_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("spool")
}

pub(crate) fn is_not_paired(conn: &Connection) -> bool {
    matches!(
        conn.close_reason(),
        Some(ConnectionError::ApplicationClosed(c)) if c.error_code == proto::CLOSE_NOT_PAIRED
    )
}

pub(crate) fn new_id() -> String {
    HEXLOWER.encode(&rand::random::<[u8; 8]>())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn acknowledge(send: &mut SendStream) -> Result<()> {
    proto::write_msg(send, &Msg::Ack).await?;
    send.finish()?;
    Ok(())
}

fn lan_only(local: &EndpointAddr, remote: &EndpointAddr) -> EndpointAddr {
    use std::net::IpAddr;
    let ips = remote.ip_addrs().filter(|b| {
        local.ip_addrs().any(|a| match (a.ip(), b.ip()) {
            (IpAddr::V4(x), IpAddr::V4(y)) => x.is_private() && x.octets()[..3] == y.octets()[..3],
            (IpAddr::V6(x), IpAddr::V6(y)) => {
                !x.is_loopback()
                    && !x.is_unspecified()
                    && !y.is_loopback()
                    && !y.is_unspecified()
                    && !x.is_unicast_link_local()
                    && x.segments()[..4] == y.segments()[..4]
            }
            _ => false,
        })
    });
    EndpointAddr::from_parts(remote.id, ips.copied().map(TransportAddr::Ip))
}

fn relay_only(addr: &EndpointAddr) -> EndpointAddr {
    EndpointAddr::from_parts(
        addr.id,
        addr.relay_urls().cloned().map(TransportAddr::Relay),
    )
}

/// Few enough addresses for a QR code and a push message, best ones first.
fn compact(addr: EndpointAddr) -> EndpointAddr {
    let mut ips: Vec<_> = addr.ip_addrs().copied().collect();
    ips.sort_by_key(|a| ip_priority(a.ip()));
    let relay = addr.relay_urls().next().cloned().map(TransportAddr::Relay);
    let direct = ips
        .into_iter()
        .take(MAX_DIRECT_ADDRS)
        .map(TransportAddr::Ip);
    EndpointAddr::from_parts(addr.id, relay.into_iter().chain(direct))
}

fn ip_priority(ip: std::net::IpAddr) -> u8 {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let octets = v4.octets();
            if v4.is_loopback() || v4.is_unspecified() {
                7
            } else if v4.is_link_local() {
                6
            } else if v4.is_private() {
                // Docker and VM bridges typically occupy .1 on private subnets.
                if octets[3] == 1 {
                    4
                } else if octets[0] == 192 && octets[1] == 168 {
                    0
                } else {
                    1
                }
            } else if octets[0] == 100 && (octets[1] & 0b1100_0000) == 64 {
                if octets[3] == 1 { 5 } else { 3 }
            } else {
                2
            }
        }
        std::net::IpAddr::V6(v6) => {
            let seg0 = v6.segments()[0];
            if v6.is_loopback() || v6.is_unspecified() {
                7
            } else if (seg0 & 0xffc0) == 0xfe80 {
                6
            } else if (seg0 & 0xfe00) == 0xfc00 {
                5
            } else {
                3
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    use super::*;

    #[test]
    fn compact_prioritizes_lan_ips_and_caps_at_eight() {
        let id = SecretKey::from_bytes(&[7; 32]).public();
        let relay: iroh::RelayUrl = "https://use1-1.relay.n0.iroh.link./".parse().unwrap();
        let addrs = [
            "127.0.0.1:43328",
            "10.200.0.1:43328",
            "100.64.0.1:43328",
            "100.64.1.1:43328",
            "100.64.2.1:43328",
            "100.64.3.1:43328",
            "100.64.4.1:43328",
            "100.64.5.1:43328",
            "100.122.239.108:43328",
            "31.166.114.115:43328",
            "172.18.6.135:43328",
            "192.168.77.47:43328",
        ]
        .into_iter()
        .map(|s| TransportAddr::Ip(s.parse::<SocketAddr>().unwrap()));
        let full = EndpointAddr::from_parts(
            id,
            std::iter::once(TransportAddr::Relay(relay.clone())).chain(addrs),
        );
        let compacted = compact(full);
        assert_eq!(compacted.relay_urls().next(), Some(&relay));
        // EndpointAddr stores addresses in a BTreeSet, so verify both that
        // priority ordering picks the right 8 addresses and how they rank.
        let p = |s: &str| ip_priority(s.parse::<IpAddr>().unwrap());
        assert!(p("192.168.77.47") < p("172.18.6.135"));
        assert!(p("172.18.6.135") < p("31.166.114.115"));
        assert!(p("31.166.114.115") < p("100.122.239.108"));
        assert!(p("100.122.239.108") < p("10.200.0.1"));
        assert!(p("10.200.0.1") < p("100.64.0.1"));
        assert!(p("100.64.0.1") < p("127.0.0.1"));

        let ips: Vec<IpAddr> = compacted.ip_addrs().map(|a| a.ip()).collect();
        assert_eq!(ips.len(), 8);
        for expected in [
            "192.168.77.47",
            "172.18.6.135",
            "31.166.114.115",
            "100.122.239.108",
            "10.200.0.1",
        ] {
            assert!(ips.contains(&expected.parse::<IpAddr>().unwrap()));
        }
        assert!(!ips.contains(&"127.0.0.1".parse::<IpAddr>().unwrap()));
    }

    #[test]
    fn relay_only_keeps_only_relays() {
        let id = SecretKey::from_bytes(&[9; 32]).public();
        let relay: iroh::RelayUrl = "https://use1-1.relay.n0.iroh.link./".parse().unwrap();
        let full = EndpointAddr::from_parts(
            id,
            [
                TransportAddr::Relay(relay.clone()),
                TransportAddr::Ip("192.168.77.47:42063".parse::<SocketAddr>().unwrap()),
                TransportAddr::Ip("100.122.239.108:42063".parse::<SocketAddr>().unwrap()),
            ],
        );
        let stripped = relay_only(&full);
        assert_eq!(stripped.id, id);
        assert_eq!(stripped.relay_urls().collect::<Vec<_>>(), vec![&relay]);
        assert_eq!(stripped.ip_addrs().count(), 0);
        let local = EndpointAddr::from_parts(
            id,
            [TransportAddr::Ip("192.168.77.23:1234".parse().unwrap())],
        );
        let direct = lan_only(&local, &full);
        assert_eq!(direct.id, full.id);
        assert_eq!(direct.relay_urls().count(), 0);
        assert_eq!(
            direct.ip_addrs().copied().collect::<Vec<_>>(),
            vec!["192.168.77.47:42063".parse::<SocketAddr>().unwrap()]
        );
        assert!(lan_only(&EndpointAddr::new(id), &full).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cancelled_local_dial_closes_its_socket() {
        let endpoint = Endpoint::builder(presets::Minimal).bind().await.unwrap();
        let retry = LocalDial(Some(endpoint.clone()));
        drop(retry);
        tokio::time::timeout(LAN_DIAL_TIMEOUT, endpoint.closed())
            .await
            .expect("local retry kept its endpoint open");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn direct_retry_uses_the_paired_identity_and_parks_with_the_phone() {
        let (phone, laptop, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let addr = laptop.inner.addr().await;
        let link = tokio::time::timeout(LAN_DIAL_TIMEOUT, phone.inner.dial_local(addr))
            .await
            .unwrap()
            .unwrap();
        assert!(laptop.peers()[0].connected);
        assert_eq!(
            phone
                .send_clipboard_now("direct".into(), None, false)
                .await
                .unwrap(),
            1
        );
        assert_eq!(laptop.latest_clipboard().unwrap().item.text, "direct");
        phone.shutdown().await;
        tokio::time::timeout(Duration::from_secs(4), link.closed())
            .await
            .unwrap();
        laptop.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn visible_phone_recovers_a_laptop_link_and_parks_without_redialing() {
        let (phone, laptop, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        assert!(!laptop.inner.expire_idle(phone.id()));
        assert!(!phone.inner.expire_idle(laptop.id()));
        let watch = tokio::spawn({
            let phone = phone.clone();
            async move { phone.watch_peers(false).await }
        });
        let link = || async {
            tokio::time::timeout(
                Duration::from_secs(6),
                phone.inner.until_linked(laptop.id()),
            )
            .await
            .expect("no connection to laptop");
            phone.inner.live(&laptop.id()).unwrap()
        };
        let first = link().await;
        phone.inner.drop_link(&first);
        let second = link().await;
        assert_ne!(first.stable_id(), second.stable_id());
        watch.abort();
        let _ = watch.await;
        phone.inner.drop_link(&second);
        tokio::time::sleep(Duration::from_millis(2300)).await;
        assert!(phone.inner.live(&laptop.id()).is_none());
        assert!(!phone.is_pending());
        assert_eq!(
            phone
                .send_clipboard_now("parked".into(), None, false)
                .await
                .unwrap(),
            1
        );
        assert_eq!(laptop.latest_clipboard().unwrap().item.text, "parked");
        phone.shutdown().await;
        laptop.shutdown().await;
    }

    fn loopback(endpoint: &Endpoint) -> SocketAddr {
        let sockets = endpoint.bound_sockets();
        let port = sockets.iter().find(|s| s.is_ipv4()).unwrap().port();
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    }

    #[tokio::test]
    async fn either_pairing_handshake_can_finish_first() {
        let (a, b, _home) = unpaired_engines(crate::DeviceKind::Laptop).await;
        // Hold the first Initial until a different connection arrives. A
        // stalled first dial should not block the second, nor should a failed
        // second dial cancel the first.
        for (dialer, slow_first) in [(&a, true), (&b, false)] {
            let host = Endpoint::builder(presets::Minimal)
                .alpns(vec![ALPN_PAIR.to_vec()])
                .bind()
                .await
                .unwrap();

            let mut addr =
                EndpointAddr::from_parts(host.id(), [TransportAddr::Ip(loopback(&host))]);
            // With two candidates the second handshake must get a fresh
            // socket, not just a new connection ID on the same routes.
            let dead = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            if !slow_first {
                addr.addrs
                    .insert(TransportAddr::Ip(dead.local_addr().unwrap()));
            }
            let serve = async {
                let first = host.accept().await.unwrap();
                let second = host.accept().await.unwrap();
                if slow_first {
                    second.refuse();
                    first.await.unwrap()
                } else {
                    first.ignore();
                    second.await.unwrap()
                }
            };
            let (conn, remote) = tokio::time::timeout(Duration::from_secs(8), async {
                tokio::join!(dialer.inner.connect_pairing(&addr), serve)
            })
            .await
            .expect("no second handshake or cancelled the first");
            let (conn, socket) = conn.unwrap();
            assert_eq!(conn.remote_id(), host.id());
            assert_eq!(remote.remote_id(), dialer.id());
            assert_eq!(socket.0.is_some(), !slow_first);
            drop(socket);
            host.close().await;
        }
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_stops_a_pairing_on_a_temporary_socket() {
        let (a, b, _home) = unpaired_engines(crate::DeviceKind::Laptop).await;
        let host = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN_PAIR.to_vec()])
            .bind()
            .await
            .unwrap();
        let dead = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let addrs = [loopback(&host), dead.local_addr().unwrap()];
        let addr = EndpointAddr::from_parts(host.id(), addrs.map(TransportAddr::Ip));
        let code = PairLink::new(addr, [7; 16]).encode().unwrap();

        let serve = async {
            // Holding the first dial leaves the win to the isolated one.
            let _first = host.accept().await.unwrap();
            let conn = host.accept().await.unwrap().await.unwrap();
            let (_send, mut recv) = conn.accept_bi().await.unwrap();
            let hello = proto::read_msg(&mut recv).await.unwrap();
            assert!(matches!(hello, Msg::Pair { .. }));
            a.shutdown().await;
            let stopped = Instant::now();
            conn.closed().await;
            stopped
        };
        let (result, stopped) = tokio::join!(a.pair(&code), serve);
        assert!(result.is_err());
        assert!(
            stopped.elapsed() < Duration::from_secs(3),
            "outlived shutdown"
        );
        assert!(a.peers().is_empty());
        host.close().await;
        b.shutdown().await;
    }

    /// Forwards UDP like a NAT, with a socket of its own per client.
    async fn route(
        host: SocketAddr,
        delay: u64,
        replies: bool,
    ) -> (SocketAddr, AbortOnDropHandle<()>) {
        use std::collections::hash_map::Entry;
        use tokio::net::UdpSocket;

        let front = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap());
        let addr = front.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut readers = tokio::task::JoinSet::new();
            let mut clients = HashMap::new();
            let mut buf = vec![0; 65536];
            loop {
                let (n, client) = front.recv_from(&mut buf).await.unwrap();
                if let Entry::Vacant(entry) = clients.entry(client) {
                    let back = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
                    let back = entry.insert(Arc::new(back)).clone();
                    let front = front.clone();
                    readers.spawn(async move {
                        let mut buf = vec![0; 65536];
                        loop {
                            let n = back.recv(&mut buf).await.unwrap();
                            if replies {
                                let _ = front.send_to(&buf[..n], client).await;
                            }
                        }
                    });
                }
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let _ = clients[&client].send_to(&buf[..n], host).await;
            }
        });
        (addr, AbortOnDropHandle::new(task))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_faster_one_way_route_blocks_neither_pairing_nor_links() {
        let (a, b, home) = unpaired_engines(crate::DeviceKind::Laptop).await;
        let host = loopback(&b.inner.endpoint);
        // The host always hears the first route first, and never gets through.
        let (one_way, _one_way) = route(host, 0, false).await;
        let (slow, _slow) = route(host, 30, true).await;
        let routes = EndpointAddr::from_parts(b.id(), [one_way, slow].map(TransportAddr::Ip));
        let mut link = PairLink::decode(&b.start_pairing().await.unwrap()).unwrap();
        link.addr = routes.clone();
        // Sooner than any fallback of the dialer.
        let code = link.encode().unwrap();
        let pair = tokio::time::timeout(PAIR_RETRY_AFTER, a.pair(&code)).await;
        assert_eq!(pair.expect("stuck pairing").unwrap().id, b.id());
        assert_eq!(b.peers()[0].id, a.id());

        // Forget the routes learned while pairing, as after a restart.
        a.shutdown().await;
        let a = start_engine(&home, "A", crate::DeviceKind::Phone, false).await;
        a.inner
            .store
            .lock()
            .unwrap()
            .peer_mut(&b.id())
            .unwrap()
            .addr = routes.clone();
        let mut events = b.events();
        a.send_text(b.id(), "hello".into()).unwrap();
        tokio::time::timeout(LAN_DIAL_TIMEOUT, async {
            loop {
                if let Event::Transfer(t) = events.recv().await.unwrap()
                    && t.phase == crate::Phase::Done
                {
                    break;
                }
            }
        })
        .await
        .expect("stuck on the one-way route");

        // Without help from the host, a socket per route gets there too.
        assert!(a.inner.dial_each(&routes).await.is_some());
        a.shutdown().await;
        b.shutdown().await;
    }

    async fn start_engine(
        dir: &tempfile::TempDir,
        name: &str,
        kind: crate::DeviceKind,
        resident: bool,
    ) -> Engine {
        let config = Config {
            data_dir: dir.path().join(name).join("data"),
            download_dir: dir.path().join(name).join("in"),
            default_name: name.into(),
            kind,
            receives: [
                "file",
                "text",
                "clipboard",
                "notification",
                "call",
                "ringing",
                "notification_dismiss",
            ]
            .map(Into::into)
            .into(),
            mark: None,
            network: Network::Local,
            resident,
        };
        Engine::start(config).await.unwrap()
    }

    async fn unpaired_engines(kind: crate::DeviceKind) -> (Engine, Engine, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let a = start_engine(&dir, "A", crate::DeviceKind::Phone, false).await;
        let b = start_engine(&dir, "B", kind, !kind.mobile()).await;
        (a, b, dir)
    }

    pub(crate) async fn paired_engines(
        kind: crate::DeviceKind,
    ) -> (Engine, Engine, tempfile::TempDir) {
        let (a, b, dir) = unpaired_engines(kind).await;
        a.pair(&b.start_pairing().await.unwrap()).await.unwrap();
        (a, b, dir)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_farewell_is_passed_on_at_once() {
        let (a, b, dir) = paired_engines(crate::DeviceKind::Laptop).await;
        let c = start_engine(&dir, "C", crate::DeviceKind::Laptop, true).await;
        c.pair(&b.start_pairing().await.unwrap()).await.unwrap();
        c.inner.link(b.id(), false).await.unwrap();
        let lists = |e: &Engine| e.peers().iter().any(|p| p.id == a.id());
        let wait = async |listed| {
            tokio::time::timeout(REPLY_TIMEOUT, async {
                while lists(&c) != listed {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        };
        wait(true).await;
        // Only B hears it from A.
        a.inner.clone().say_farewell(b.id()).await.unwrap();
        assert!(!lists(&b));
        wait(false).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_learns_about_a_change_during_its_greeting() {
        let (a, b, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let conn = connect(&a.inner.endpoint, &b.inner.endpoint.addr(), ALPN_LINK)
            .await
            .unwrap();
        let me = a.inner.device_info_now();
        let told = me.receives.clone().unwrap();
        a.inner.greet(&conn, true, me).await.unwrap();

        // A has already sent its list, but the link is still invisible to
        // receive-list changes. Both sides of a handshake adopt this way.
        a.set_receivable(&[content::CLIPBOARD], false).unwrap();
        a.set_features(crate::Features {
            clipboard: false,
            ..a.features()
        });
        let mut events = b.events();
        let mut learns = async |on: bool| {
            tokio::time::timeout(REPLY_TIMEOUT, async {
                while b.peers()[0].receives.contains(content::CLIPBOARD) != on {
                    events.recv().await.unwrap();
                }
            })
            .await
            .unwrap();
        };
        a.inner.adopt(conn, None, told);
        learns(false).await;

        // Whichever writer goes last must tell the link it can now send.
        let features = a.clone();
        let list = a.clone();
        let (first, second) = tokio::join!(
            tokio::spawn(async move { features.set_features(crate::Features::default()) }),
            tokio::spawn(async move { list.set_receivable(&[content::CLIPBOARD], true).unwrap() }),
        );
        first.unwrap();
        second.unwrap();
        learns(true).await;
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mobile_peer_can_sleep_and_reconnect_after_a_network_change() {
        let (phone, tablet, _home) = paired_engines(crate::DeviceKind::Tablet).await;
        let watch = tokio::spawn({
            let phone = phone.clone();
            async move { phone.watch_peers(false).await }
        });
        let connected = || {
            tokio::time::timeout(
                Duration::from_secs(5),
                phone.inner.until_linked(tablet.id()),
            )
        };
        connected().await.unwrap();
        let first = phone.inner.live(&tablet.id()).unwrap();
        phone.inner.drop_link(&first);
        tokio::time::sleep(Duration::from_millis(2300)).await;
        assert!(phone.inner.live(&tablet.id()).is_none());
        phone.network_changed().await;
        connected().await.unwrap();
        phone.shutdown().await;
        watch.await.unwrap();
        tablet.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn laptop_recovers_a_phone_that_cannot_dial_back() {
        let (phone, laptop, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let watch = tokio::spawn({
            let laptop = laptop.clone();
            async move { laptop.watch_peers(true).await }
        });
        let linked = || {
            tokio::time::timeout(
                Duration::from_secs(6),
                phone.inner.until_linked(laptop.id()),
            )
        };
        linked().await.unwrap();
        let first = phone.inner.live(&laptop.id()).unwrap();
        phone.inner.drop_link(&first);
        linked().await.unwrap();
        assert_ne!(
            phone.inner.live(&laptop.id()).unwrap().stable_id(),
            first.stable_id()
        );
        assert!(laptop.inner.wakes.lock().unwrap().is_empty());
        laptop.shutdown().await;
        watch.await.unwrap();
        phone.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn persistent_phone_recovers_a_tablet_without_a_push_or_network_change() {
        let (phone, tablet, _home) = paired_engines(crate::DeviceKind::Tablet).await;
        let watch = tokio::spawn({
            let phone = phone.clone();
            async move { phone.watch_peers(true).await }
        });
        let linked = || {
            tokio::time::timeout(
                Duration::from_secs(6),
                phone.inner.until_linked(tablet.id()),
            )
        };
        linked().await.unwrap();
        let first = phone.inner.live(&tablet.id()).unwrap();
        phone.inner.drop_link(&first);
        linked().await.unwrap();
        assert_ne!(
            phone.inner.live(&tablet.id()).unwrap().stable_id(),
            first.stable_id()
        );
        assert!(!phone.is_pending());
        assert!(phone.inner.wakes.lock().unwrap().is_empty());
        watch.abort();
        let _ = watch.await;
        phone.shutdown().await;
        tablet.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn versions_are_advisory_and_refresh_on_contact() {
        let (phone, laptop, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let id = laptop.id();
        assert!(phone.peers()[0].version_note.is_empty());
        let mut device = serde_json::to_value(laptop.inner.device_info_now()).unwrap();
        device.as_object_mut().unwrap().remove("version");
        let greet = |value| {
            phone
                .inner
                .update_peer(&id, serde_json::from_value(value).unwrap(), &None);
            phone.peers()[0].version_note.clone()
        };
        assert_eq!(greet(device.clone()), "Older version of Selo");
        device["version"] = "99.0.0".into();
        assert!(greet(device.clone()).contains("99.0.0"));
        device["version"] = "99.0.0\nFake warning".into();
        assert!(greet(device).is_empty());
        phone.inner.link(id, false).await.unwrap();
        assert!(phone.peers()[0].version_note.is_empty());
        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_clipboard_declaration_is_sufficient_for_a_targeted_copy() {
        let (phone, laptop, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let id = laptop.id();
        let mut device = laptop.inner.device_info_now();
        device.receives = Some([content::CLIPBOARD.into()].into());
        phone.inner.update_peer(&id, device.clone(), &None);
        phone
            .send_clipboard_now("selected".into(), Some(vec![id]), true)
            .await
            .unwrap();
        assert!(phone.inner.clipboard_for_greeting(&id).is_some());
        device.receives = None;
        phone.inner.update_peer(&id, device, &None);
        assert!(phone.inner.clipboard_for_greeting(&id).is_none());
        assert!(
            phone
                .set_clipboard("again".into(), Some(vec![id]), true)
                .is_err()
        );
        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn incompatible_protocol_warns_and_queued_transfer_recovers() {
        let (phone, laptop, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        laptop
            .inner
            .endpoint
            .set_alpns(vec![b"selo-link/1".to_vec()]);
        let id = laptop.id();
        let link = laptop.start_pairing().await.unwrap();
        assert_eq!(
            phone.pair(&link).await.unwrap_err().to_string(),
            proto::UPDATE_BOTH
        );
        phone.send_text(id, "queued".into()).unwrap();
        tokio::time::timeout(Duration::from_secs(6), async {
            while !phone.peers()[0].version_note.contains("Update") {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("missing update warning");
        assert!(!phone.transfers()[0].phase.is_final());
        laptop.inner.endpoint.set_alpns(vec![ALPN_LINK.to_vec()]);
        tokio::time::timeout(Duration::from_secs(8), async {
            while !phone.transfers()[0].phase.is_final() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("queued text did not resume");
        assert_eq!(phone.transfers()[0].phase, crate::Phase::Done);
        assert_eq!(laptop.transfers()[0].text.as_deref(), Some("queued"));
        assert!(phone.peers()[0].version_note.is_empty());
        phone.shutdown().await;
        laptop.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn clipboard_falls_back_to_a_link_if_push_cannot_deliver() {
        let (phone, tablet, _home) = paired_engines(crate::DeviceKind::Tablet).await;
        for text in ["short".to_string(), "long".repeat(2000)] {
            // The push service cannot be used, but the tablet is reachable locally.
            phone
                .inner
                .store
                .lock()
                .unwrap()
                .peer_mut(&tablet.id())
                .unwrap()
                .wake = Some(WakeTarget {
                inline: true,
                url: "https://127.0.0.1:1/".into(),
                p256dh: String::new(),
                auth: String::new(),
                vapid_pkcs8: String::new(),
            });
            if let Some(conn) = phone.inner.live(&tablet.id()) {
                phone.inner.drop_link(&conn);
            }
            assert_eq!(
                phone
                    .send_clipboard_now(text.clone(), None, false)
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(tablet.latest_clipboard().unwrap().item.text, text);
        }
        phone.shutdown().await;
        tablet.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn link_waiter_survives_leader_cancel() {
        let a_dir = tempfile::tempdir().unwrap();
        let b_dir = tempfile::tempdir().unwrap();
        let a = Engine::start(Config {
            data_dir: a_dir.path().join("data"),
            download_dir: a_dir.path().join("in"),
            default_name: "Ana".into(),
            kind: crate::DeviceKind::Laptop,
            receives: [
                "file",
                "text",
                "clipboard",
                "notification",
                "call",
                "ringing",
                "notification_dismiss",
            ]
            .map(Into::into)
            .into(),
            mark: None,
            network: Network::Local,
            resident: false,
        })
        .await
        .unwrap();
        let b = Engine::start(Config {
            data_dir: b_dir.path().join("data"),
            download_dir: b_dir.path().join("in"),
            default_name: "Ben".into(),
            kind: crate::DeviceKind::Laptop,
            receives: [
                "file",
                "text",
                "clipboard",
                "notification",
                "call",
                "ringing",
                "notification_dismiss",
            ]
            .map(Into::into)
            .into(),
            mark: None,
            network: Network::Local,
            resident: true,
        })
        .await
        .unwrap();
        let code = b.start_pairing().await.unwrap();
        a.pair(&code).await.unwrap();
        // Drop any link opened during pairing and point Ana at a dead port.
        let good_addr = {
            let store = a.inner.store.lock().unwrap();
            store.peer(&b.id()).unwrap().addr.clone()
        };
        {
            let mut store = a.inner.store.lock().unwrap();
            store.peer_mut(&b.id()).unwrap().addr = EndpointAddr::from_parts(
                b.id(),
                [TransportAddr::Ip("127.0.0.1:1".parse().unwrap())],
            );
        }
        let leader = tokio::spawn({
            let inner = a.inner.clone();
            let id = b.id();
            async move { inner.link(id, false).await }
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let waiter = tokio::spawn({
            let inner = a.inner.clone();
            let id = b.id();
            async move { inner.link(id, false).await }
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        leader.abort();
        // Restore Ben's real address so the surviving waiter connects cleanly.
        {
            let mut store = a.inner.store.lock().unwrap();
            store.peer_mut(&b.id()).unwrap().addr = good_addr;
        }
        let conn = tokio::time::timeout(Duration::from_secs(10), waiter)
            .await
            .expect("waiter must not hang after leader abort")
            .unwrap()
            .expect("waiter must connect once peer address is restored");
        assert_eq!(conn.remote_id(), b.id());
        a.shutdown().await;
        b.shutdown().await;
    }

    fn is_refusal(msg: &Msg) -> bool {
        let Msg::Reject { reason, code } = msg else {
            return false;
        };
        reason == proto::NOT_TAKEN && code.as_deref() == Some(proto::CODE_NOT_TAKEN)
    }

    /// Sends a message as another version or client would.
    pub(crate) async fn raw(conn: &Connection, msg: serde_json::Value) -> Msg {
        raw_data(conn, msg, &[]).await
    }

    pub(crate) async fn raw_data(conn: &Connection, msg: serde_json::Value, bytes: &[u8]) -> Msg {
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        let body = msg.to_string().into_bytes();
        let len = (body.len() as u32).to_be_bytes();
        send.write_all(&len).await.unwrap();
        send.write_all(&body).await.unwrap();
        send.write_all(bytes).await.unwrap();
        send.finish().unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(5), proto::read_msg(&mut recv));
        reply.await.expect("no answer").unwrap()
    }

    #[tokio::test]
    async fn content_from_a_newer_version_is_refused() {
        let (a, b, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let conn = a.inner.link(b.id(), false).await.unwrap();
        for msg in [
            serde_json::json!({"type": "media", "title": "Song"}),
            // Known message, but nothing in it that we could show or save.
            serde_json::json!({"type": "offer", "id": "new-1", "contact": {"name": "Dana"}}),
        ] {
            let reply = raw(&conn, msg).await;
            assert!(is_refusal(&reply), "{reply:?}");
        }
        // An unknown value in an otherwise valid schema.
        let data = Data::json(
            content::CALL,
            &serde_json::json!({
                "id": "1", "caller": "Dana", "app": "Phone", "phase": "on_hold", "timestamp_ms": 1
            }),
        );
        let header = serde_json::to_value(Msg::Data(data.clone())).unwrap();
        assert!(is_refusal(&raw_data(&conn, header, &data.body).await));
        assert!(b.transfers().is_empty(), "nothing arrived");
        assert!(conn.close_reason().is_none(), "the link still works");

        // A one-time code says so too, and is still good for something else.
        let (link, _) = b.start_receiving().await.unwrap();
        let link = PairLink::decode_as(&link, "selo://receive/").unwrap();
        let addr = b.inner.endpoint.addr();
        let guest = a.inner.endpoint.connect(addr, proto::ALPN_ONCE);
        let (mut send, mut recv) = guest.await.unwrap().open_bi().await.unwrap();
        send.write_all(&link.secret).await.unwrap();
        assert!(matches!(proto::read_msg(&mut recv).await, Ok(Msg::Ack)));
        let body = br#"{"type":"offer","id":"new-2","contact":{}}"#;
        send.write_all(&(body.len() as u32).to_be_bytes())
            .await
            .unwrap();
        send.write_all(body).await.unwrap();
        let reply = proto::read_msg(&mut recv).await.unwrap();
        assert!(is_refusal(&reply), "{reply:?}");
        assert!(b.inner.invitation.lock().unwrap().is_some());

        let from = serde_json::to_value(b.inner.endpoint.addr()).unwrap();
        let push =
            serde_json::json!({"from": from, "payload": {"capability": "media", "body": "Song"}});
        a.handle_wake(push.to_string().as_bytes()).unwrap();
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test]
    async fn an_unusual_greeting_still_connects() {
        let (a, b, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let conn = a.inner.link(b.id(), false).await.unwrap();
        let mut device = serde_json::to_value(a.inner.device_info_now()).unwrap();
        // The form of the list is a promise to every other version and client.
        assert_eq!(
            device["receives"],
            serde_json::json!({"call": {}, "clipboard": {}, "file": {}, "notification": {}, "text": {}, "ringing": {}, "notification_dismiss": {}})
        );
        device["kind"] = "tv".into();
        device["surround_sound"] = true.into();
        let mut greet = async |receives: serde_json::Value| {
            device["receives"] = receives;
            let hello = serde_json::json!({"type": "hello", "device": device, "news": [1]});
            assert!(matches!(raw(&conn, hello).await, Msg::Hello { .. }));
            let names = || b.peers()[0].receives.iter().cloned().collect::<Vec<_>>();
            tokio::time::sleep(Duration::from_millis(100)).await;
            names()
        };
        let odd = serde_json::json!({
            "file": {"largest": 1000}, "org.example.todo": {}, "text": null, "No name": {}, "": {},
        });
        assert_eq!(greet(odd).await, ["file", "org.example.todo"]);
        let many: serde_json::Map<_, _> = (0..5000)
            .map(|i| format!("a{i}.example"))
            .chain(["file".into()])
            .map(|name| (name, serde_json::json!({})))
            .collect();
        let kept = greet(many.into()).await;
        assert_eq!(kept.len(), 64);
        assert!(kept.iter().all(|n| n.contains('.')), "no name has priority");
        // A malformed list grants nothing.
        assert!(greet("all".into()).await.is_empty());
        assert_eq!(b.peers()[0].kind, crate::DeviceKind::Desktop);
        a.shutdown().await;
        b.shutdown().await;
    }

    #[test]
    fn text_cannot_hide_behind_files() {
        let both = serde_json::json!({"id": "1", "files": [{"path": "a", "size": 1}], "text": "b"});
        let offer: proto::Offer = serde_json::from_value(both).unwrap();
        assert_eq!(offer.content(), content::UNKNOWN);
    }

    #[tokio::test]
    async fn a_refusal_is_final_and_keeps_the_link() {
        let (a, b, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let conn = a.inner.link(b.id(), false).await.unwrap();
        // As if the news that it is off had not arrived yet.
        b.inner
            .receivable
            .lock()
            .unwrap()
            .remove(content::CLIPBOARD);
        let sent = a.send_clipboard_now("late".into(), Some(vec![b.id()]), true);
        assert_eq!(sent.await.unwrap(), 0);
        assert!(b.latest_clipboard().is_none());
        assert!(conn.close_reason().is_none());
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test]
    async fn a_device_without_a_list_gets_nothing() {
        let (a, b, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let id = b.id();
        let mut old = serde_json::to_value(b.inner.device_info_now()).unwrap();
        old.as_object_mut().unwrap().remove("receives");
        old["accepts"]["calls"] = false.into();
        let greet = |value| {
            let device = serde_json::from_value(value).unwrap();
            a.inner.update_peer(&id, device, &None);
            a.peers()[0].receives.iter().cloned().collect::<Vec<_>>()
        };
        assert!(greet(old.clone()).is_empty());
        // Names that only its client knows are kept.
        old["receives"] = serde_json::json!({"file": {}, "org.example.todo": {}});
        assert_eq!(greet(old), ["file", "org.example.todo"]);
        let error = a.send_text(id, "hi".into()).unwrap_err().to_string();
        assert!(error.contains("doesn’t accept text"), "{error}");
        assert!(a.transfers().is_empty());
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_image_does_not_replace_newer_text() {
        let (a, b, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        b.set_receivable(&[content::CLIPBOARD_IMAGE], true).unwrap();
        let conn = a.inner.link(b.id(), false).await.unwrap();
        let image = b"\x89PNG\r\n\x1a\n and so on";
        let header = |mime: &str| {
            let mut data = Data::stream(content::CLIPBOARD_IMAGE, new_id(), image.len() as u64);
            data.metadata = serde_json::json!({"mime":mime,"size":image.len(),"timestamp_ms":1});
            Msg::Data(data)
        };
        let offer = async |mime| {
            let (mut send, mut recv) = conn.open_bi().await.unwrap();
            proto::write_msg(&mut send, &header(mime)).await.unwrap();
            let answer = proto::read_msg(&mut recv).await.unwrap();
            (send, recv, answer)
        };
        let mut events = b.events();
        let (mut send, mut recv, answer) = offer("image/png").await;
        assert!(matches!(answer, Msg::Accept { .. }), "{answer:?}");
        assert_eq!(
            a.send_clipboard_now("newer".into(), None, true)
                .await
                .unwrap(),
            1
        );
        send.write_all(image).await.unwrap();
        send.finish().unwrap();
        // The text has the later timestamp, unlike one that came with it.
        assert!(matches!(proto::read_msg(&mut recv).await, Ok(Msg::Done)));
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(event, Event::ClipboardImage(_)));
        }
        let left = std::fs::read_dir(b.inner.images_dir()).unwrap().count();
        assert_eq!(left, 0);

        // A type from a newer version, and bytes that are not what they claim.
        let (.., answer) = offer("image/avif").await;
        assert!(matches!(answer, Msg::Reject { .. }), "{answer:?}");
        let (mut send, mut recv, _) = offer("image/png").await;
        send.write_all(&vec![0; image.len()]).await.unwrap();
        send.finish().unwrap();
        let answer = proto::read_msg(&mut recv).await.unwrap();
        assert!(matches!(answer, Msg::Reject { .. }), "{answer:?}");
        assert!(conn.close_reason().is_none());
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_requested_image_wakes_a_phone() {
        let (a, phone, _home) = paired_engines(crate::DeviceKind::Phone).await;
        let id = phone.id();
        // A push shows as a connection here.
        let push = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        push.set_nonblocking(true).unwrap();
        {
            let mut store = a.inner.store.lock().unwrap();
            let peer = store.peer_mut(&id).unwrap();
            peer.receives = Some([content::CLIPBOARD_IMAGE.into()].into());
            let url = format!("https://{}/", push.local_addr().unwrap());
            peer.wake = Some(wake::target_for_test(url));
        }
        phone.shutdown().await;
        while a.inner.live(&id).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let send = |byte, explicit| {
            let image = [b"\x89PNG\r\n\x1a\n".as_slice(), &[byte]].concat();
            a.set_clipboard_image(image, None, explicit).unwrap();
        };
        send(1, false);
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(push.accept().is_err());
        send(2, true);
        tokio::time::timeout(Duration::from_secs(5), async {
            while push.accept().is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the phone was not woken");
        a.shutdown().await;
    }
}
