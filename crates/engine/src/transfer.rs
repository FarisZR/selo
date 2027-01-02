use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use data_encoding::HEXLOWER;
use iroh::{
    EndpointId,
    endpoint::{Connection, ReadError, RecvStream, SendStream, WriteError},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

use crate::{
    Direction, Event, Phase, Source, Transfer,
    engine::{Inner, NotPaired, is_not_paired, spool_dir},
    files,
    proto::{self, Data, Msg, Offer, OfferFile, RESET_CANCELLED, content},
    store::{FailedSend, Queued, QueuedFile},
};

const CHUNK: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// The receiver answers an offer without asking anyone, so silence means the
/// link is dead even if QUIC has not noticed yet.
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a link from earlier gets to answer before we make a new one.
const OLD_LINK_TIMEOUT: Duration = Duration::from_secs(2);
/// Room left on the receiver's disk.
const SPACE_MARGIN: u64 = 64 * 1024 * 1024;
/// Temporary copies made for offline devices expire on the same 7-day window
/// as unfinished downloads.
const SPOOL_MAX_AGE_MS: u64 = 7 * 24 * 3600 * 1000;
const BACKOFF_SECS: [u64; 8] = [1, 2, 5, 15, 30, 60, 120, 300];

pub(crate) fn spool_expired(spooled_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(spooled_ms) >= SPOOL_MAX_AGE_MS
}

pub(crate) fn spool_expired_error(peer_name: &str) -> String {
    format!("Could not reach {peer_name} for 7 days. Send again.")
}

/// Top-level entry name under `spool/` for a path, handling relative and
/// symlinked `data_dir` configurations consistently.
pub(crate) fn spool_entry(spool: &Path, path: &Path) -> Option<std::ffi::OsString> {
    let rel = std::fs::canonicalize(spool)
        .ok()
        .and_then(|root| {
            std::fs::canonicalize(path)
                .ok()
                .and_then(|p| p.strip_prefix(&root).ok().map(Path::to_owned))
        })
        .or_else(|| {
            let root = std::path::absolute(spool).ok()?;
            let p = std::path::absolute(path).ok()?;
            p.strip_prefix(&root).ok().map(Path::to_owned)
        })?;
    rel.components().next().map(|c| c.as_os_str().to_owned())
}

enum Delivery {
    Complete,
    /// The link is healthy. Give the receiver time to drain its inbox.
    Busy,
}

struct Progress {
    last_emit: Instant,
    sample: Instant,
    bytes: u64,
    rate: Option<u64>,
}

impl Progress {
    fn new(offset: u64) -> Self {
        let now = Instant::now();
        Self {
            last_emit: now,
            sample: now,
            bytes: offset,
            rate: None,
        }
    }

    fn record(&mut self, now: Instant, moved: u64) {
        self.last_emit = now;
        let elapsed = now.duration_since(self.sample);
        if elapsed < Duration::from_secs(1) {
            return;
        }
        let speed = moved.saturating_sub(self.bytes) as f64 / elapsed.as_secs_f64();
        // Smooth short bursts without counting a previous attempt's bytes or downtime.
        let rate = match self.rate {
            Some(old) if elapsed < Duration::from_secs(5) => (old as f64 * 2.0 + speed) / 3.0,
            _ => speed,
        };
        self.rate = Some((rate.round() as u64).max(1));
        self.bytes = moved;
        self.sample = now;
    }
}

pub(crate) struct Job {
    pub id: String,
    pub peer: EndpointId,
    pub cancel: CancellationToken,
    /// Ends the current attempt so that a newer one can take over.
    attempt: Mutex<CancellationToken>,
    running: tokio::sync::Mutex<()>,
    info: Mutex<Transfer>,
    moved: AtomicU64,
    progress: Mutex<Progress>,
    last_progress: Mutex<Instant>,
    outgoing: bool,
    once: Option<crate::once::Destination>,
    sources: Mutex<Arc<Vec<Source>>>,
    data: Mutex<Option<Data>>,
    /// When a temporary copy in `spool/` was first kept, or 0 if none.
    spooled_ms: AtomicU64,
}

/// Why an attempt ended.
enum Stop {
    /// Worth trying again.
    Link(anyhow::Error),
    /// Not worth trying again; the text is for the user.
    Fatal(String),
    Cancelled,
}

impl From<anyhow::Error> for Stop {
    fn from(e: anyhow::Error) -> Self {
        Self::Link(e)
    }
}

impl Job {
    fn new(
        id: String,
        peer: EndpointId,
        info: Transfer,
        sources: Vec<Source>,
        once: Option<crate::once::Destination>,
        data: Option<Data>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            peer,
            cancel: CancellationToken::new(),
            attempt: Default::default(),
            running: Default::default(),
            once,
            data: Mutex::new(data),
            outgoing: info.direction == Direction::Send,
            info: Mutex::new(info),
            moved: AtomicU64::new(0),
            progress: Mutex::new(Progress::new(0)),
            last_progress: Mutex::new(Instant::now()),
            sources: Mutex::new(Arc::new(sources)),
            spooled_ms: AtomicU64::new(0),
        })
    }

    pub fn mark_spooled(&self, at_ms: u64) {
        let _ =
            self.spooled_ms
                .compare_exchange(0, at_ms.max(1), Ordering::Relaxed, Ordering::Relaxed);
    }

    pub fn spooled_ms(&self) -> Option<u64> {
        let ms = self.spooled_ms.load(Ordering::Relaxed);
        (ms > 0).then_some(ms)
    }

    fn spool_expired(&self, now_ms: u64) -> bool {
        self.once.is_none()
            && self
                .spooled_ms()
                .is_some_and(|at| spool_expired(at, now_ms))
    }

    pub fn outgoing(
        id: String,
        peer: EndpointId,
        peer_name: String,
        sources: Vec<Source>,
        text: Option<String>,
        once: Option<crate::once::Destination>,
        data: Option<Data>,
    ) -> Arc<Self> {
        let info = Transfer {
            id: id.clone(),
            peer,
            peer_name,
            direction: Direction::Send,
            phase: Phase::Connecting,
            names: match &data {
                Some(item) => vec![item.capability.clone()],
                None => top_level(sources.iter().map(|s| s.name.as_str())),
            },
            file_count: sources.len(),
            text,
            bytes_done: 0,
            bytes_per_second: None,
            seconds_remaining: None,
            bytes_total: sources.iter().map(|s| s.size).sum(),
            direct: false,
            saved: Vec::new(),
            error: None,
        };
        Self::new(id, peer, info, sources, once, data)
    }

    // Build the header once for this attempt. Only the guest protocol
    // needs an Offer. A custom body already has its header in the queue.
    fn request(&self, sources: &[Source], total: u64) -> Result<Msg, Stop> {
        let mut data = if let Some(data) = self.data.lock().unwrap().clone() {
            data
        } else {
            let files: Vec<_> = sources.iter().map(Source::offer).collect();
            let id = wire_id(&self.id, &files);
            let text = self.info.lock().unwrap().text.clone();
            if self.once.is_some() {
                return Ok(Msg::Offer(Offer {
                    id,
                    files,
                    text,
                    eager: false,
                }));
            }
            if let Some(text) = text {
                Data::new(content::TEXT, id, text.into_bytes())
            } else {
                let mut data = Data::stream(content::FILE, id, total);
                data.metadata =
                    serde_json::to_value(files).map_err(|e| Stop::Fatal(e.to_string()))?;
                data
            }
        };
        data.queued = true;
        Ok(Msg::Data(data))
    }

    fn incoming(
        peer: EndpointId,
        peer_name: String,
        offer: &Offer,
        data: Option<Data>,
    ) -> Arc<Self> {
        let info = Transfer {
            id: offer.id.clone(),
            peer,
            peer_name,
            direction: Direction::Receive,
            phase: Phase::Active,
            names: match &data {
                Some(item) => vec![item.capability.clone()],
                None => top_level(offer.files.iter().map(|f| f.path.as_str())),
            },
            file_count: offer.files.len(),
            text: offer.text.clone(),
            bytes_done: 0,
            bytes_per_second: None,
            seconds_remaining: None,
            bytes_total: offer
                .files
                .iter()
                .map(|f| f.size)
                .fold(0, u64::saturating_add),
            direct: false,
            saved: Vec::new(),
            error: None,
        };
        Self::new(offer.id.clone(), peer, info, Vec::new(), None, data)
    }

    fn partial_dir(&self, inner: &Inner) -> PathBuf {
        if self.data.lock().unwrap().is_some() {
            files::partial_dir(&inner.inbox_dir(), &self.id)
        } else {
            let key = format!("{}-{}", self.peer.fmt_short(), self.id);
            files::partial_dir(&inner.config.download_dir, &key)
        }
    }

    pub fn discard_partial(&self, inner: &Inner) {
        let dir = self.partial_dir(inner);
        let _ = std::fs::remove_dir_all(&dir);
        if let Some(parent) = dir.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }

    pub fn snapshot(&self) -> Arc<Transfer> {
        let mut info = self.info.lock().unwrap().clone();
        info.bytes_done = self.moved.load(Ordering::Relaxed).min(info.bytes_total);
        if info.phase == Phase::Active && info.bytes_done < info.bytes_total {
            let progress = self.progress.lock().unwrap();
            if let Some(rate) = progress
                .rate
                .filter(|_| progress.last_emit.elapsed() < Duration::from_secs(5))
            {
                info.bytes_per_second = Some(rate);
                info.seconds_remaining = Some((info.bytes_total - info.bytes_done).div_ceil(rate));
            }
        }
        Arc::new(info)
    }

    fn start_progress(&self, offset: u64) {
        self.moved.store(offset, Ordering::Relaxed);
        *self.progress.lock().unwrap() = Progress::new(offset);
    }

    pub fn is_live(&self, grace: Duration) -> bool {
        match self.info.lock().unwrap().phase {
            Phase::Active => true,
            Phase::Connecting | Phase::Waiting => {
                self.last_progress.lock().unwrap().elapsed() < grace
            }
            _ => false,
        }
    }

    fn update(&self, inner: &Inner, change: impl FnOnce(&mut Transfer)) {
        {
            let mut info = self.info.lock().unwrap();
            if self.outgoing && info.phase.is_final() {
                return;
            }
            change(&mut info);
        }
        inner.touch();
        inner.emit(Event::Transfer(self.snapshot()));
    }

    fn set_phase(&self, inner: &Inner, phase: Phase) {
        if self.info.lock().unwrap().phase != phase {
            self.update(inner, |t| t.phase = phase);
        }
    }

    pub fn fail(&self, inner: &Inner, error: String) {
        info!(id = self.id, "transfer failed: {error}");
        self.update(inner, |t| {
            t.phase = Phase::Failed;
            t.error = Some(error);
        });
    }

    fn progress(&self, inner: &Inner, bytes: u64) {
        let moved = self.moved.fetch_add(bytes, Ordering::Relaxed) + bytes;
        let mut progress = self.progress.lock().unwrap();
        if progress.last_emit.elapsed() >= PROGRESS_INTERVAL {
            progress.record(Instant::now(), moved);
            drop(progress);
            *self.last_progress.lock().unwrap() = Instant::now();
            inner.touch();
            inner.emit(Event::Transfer(self.snapshot()));
        }
    }

    /// Ends whatever attempt is running and starts a new one.
    fn next_attempt(&self) -> CancellationToken {
        let token = CancellationToken::new();
        std::mem::replace(&mut *self.attempt.lock().unwrap(), token.clone()).cancel();
        token
    }

    /// Finishes cancelling a waiting incoming job that has no active attempt.
    pub fn try_cancel_idle(&self, inner: &Inner) -> bool {
        if self.outgoing {
            return false;
        }
        let Ok(_guard) = self.running.try_lock() else {
            return false;
        };
        let mut info = self.info.lock().unwrap();
        if info.phase.is_final() {
            return false;
        }
        info.phase = Phase::Cancelled;
        drop(info);
        inner.touch();
        inner.emit(Event::Transfer(self.snapshot()));
        true
    }

    fn needs_saving(&self) -> bool {
        self.outgoing
            && !self.info.lock().unwrap().phase.is_final()
            && self.sources.lock().unwrap().iter().any(Source::is_lent)
    }

    /// The part that must survive a restart, if this job still has work.
    pub fn queued(&self, failures: &mut Vec<FailedSend>) -> Option<Queued> {
        let info = self.info.lock().unwrap();
        if self.outgoing && info.phase == Phase::Failed && info.file_count > 0 {
            failures.push(FailedSend {
                id: self.id.clone(),
                peer: self.peer,
                peer_name: info.peer_name.clone(),
                names: info.names.clone(),
                file_count: info.file_count,
                error: info.error.clone()?,
            });
        }
        if !self.outgoing || info.phase.is_final() {
            return None;
        }
        let sources = self.sources.lock().unwrap().clone();
        let files = sources
            .iter()
            .map(|s| {
                Some(QueuedFile {
                    version: Some(s.version.clone()),
                    path: s.path.clone()?,
                    name: s.name.clone(),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Queued {
            once: self.once.clone(),
            id: self.id.clone(),
            peer: self.peer,
            files,
            text: info.text.clone(),
            data: self.data.lock().unwrap().clone(),
            spooled_ms: self.spooled_ms(),
        })
    }

    pub fn from_failure(failure: FailedSend) -> Arc<Self> {
        let job = Self::outgoing(
            failure.id,
            failure.peer,
            failure.peer_name,
            vec![],
            None,
            None,
            None,
        );
        {
            let mut info = job.info.lock().unwrap();
            info.phase = Phase::Failed;
            info.error = Some(failure.error);
            info.names = failure.names;
            info.file_count = failure.file_count;
        }
        job
    }
}

pub(crate) fn top_level<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let top = name.split('/').next().unwrap_or(name);
        let nested = top.len() != name.len();
        if !nested || out.last().is_none_or(|last| last != top) {
            out.push(top.to_owned());
        }
    }
    out
}

/// Names the exact content being offered. If a file changes between two
/// attempts the id changes with it, so old bytes are never joined to new.
fn wire_id(id: &str, files: &[OfferFile]) -> String {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    for f in files {
        ctx.update(f.path.as_bytes());
        ctx.update(&[0]);
        ctx.update(&f.size.to_be_bytes());
        ctx.update(&f.mtime.unwrap_or(0).to_be_bytes());
    }
    format!("{id}-{}", HEXLOWER.encode(&ctx.finish().as_ref()[..6]))
}

// Sending

impl Inner {
    pub async fn run_outgoing(self: Arc<Self>, job: Arc<Job>) {
        let mut failures = 0;
        loop {
            if job.cancel.is_cancelled() {
                job.update(&self, |t| t.phase = Phase::Cancelled);
                break;
            }
            job.set_phase(&self, Phase::Connecting);
            let before = job.moved.load(Ordering::Relaxed);
            let result = tokio::select! {
                biased;
                _ = job.cancel.cancelled() => Err(Stop::Cancelled),
                _ = self.shutdown.cancelled() => return,
                r = self.attempt(&job) => r,
            };
            match result {
                Ok(Delivery::Complete) => {
                    job.update(&self, |t| t.phase = Phase::Done);
                    info!(id = job.id, "sent");
                }
                // Whatever else went wrong, such as its device being gone.
                Err(_) | Ok(Delivery::Busy) if job.cancel.is_cancelled() => {
                    job.update(&self, |t| t.phase = Phase::Cancelled);
                }
                Err(Stop::Cancelled) => job.update(&self, |t| t.phase = Phase::Cancelled),
                Err(Stop::Fatal(error)) => job.fail(&self, error),
                Err(Stop::Link(_)) | Ok(Delivery::Busy) => {
                    let busy = matches!(result, Ok(Delivery::Busy));
                    if let Err(Stop::Link(e)) = result {
                        debug!(id = job.id, "attempt failed: {e:#}");
                    }
                    failures = if job.moved.load(Ordering::Relaxed) > before {
                        0
                    } else {
                        failures + 1
                    };
                    job.set_phase(&self, Phase::Waiting);
                    let pause = BACKOFF_SECS[failures.min(BACKOFF_SECS.len() - 1)];
                    tokio::select! {
                        biased;
                        _ = job.cancel.cancelled() => {}
                        _ = self.shutdown.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(pause)) => {}
                        _ = self.until_linked(job.peer), if !busy => {
                            // A live link that just failed us needs a moment.
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                    }
                    continue;
                }
            }
            break;
        }
        job.data.lock().unwrap().take();
        self.release(&job);
        self.save_queue();
    }

    /// Makes one copy of files another app lent us, for all their recipients.
    pub(crate) fn save_lent(&self, job: &Job) -> Result<()> {
        let _guard = self.spool.lock().unwrap();
        if !job.needs_saving() {
            return Ok(());
        }
        let sources = job.sources.lock().unwrap().clone();
        let dir = spool_dir(&self.config.data_dir).join(&job.id);
        let saved = sources
            .iter()
            .map(|s| s.saved(&dir))
            .collect::<Result<Vec<_>>>()
            .inspect_err(|_| {
                let _ = std::fs::remove_dir_all(&dir);
            })?;
        *job.sources.lock().unwrap() = Arc::new(saved);
        job.mark_spooled(crate::continuity::now_ms());
        Ok(())
    }

    /// History only needs the snapshot, never the bytes or open files.
    fn release(&self, job: &Job) {
        let _guard = self.spool.lock().unwrap();
        let sources = std::mem::take(&mut *job.sources.lock().unwrap());
        self.remove_spooled(sources.iter().filter_map(Source::stored), &job.id);
    }

    /// Deletes copies that no other recipient still needs.
    pub(crate) fn remove_spooled(&self, paths: impl Iterator<Item = PathBuf>, id: &str) {
        let spool = spool_dir(&self.config.data_dir);
        let mut entries: Vec<_> = paths.filter_map(|p| spool_entry(&spool, &p)).collect();
        entries.push(std::ffi::OsString::from(id));
        entries.sort();
        entries.dedup();
        let jobs = self.jobs.lock().unwrap().clone();
        for name in entries {
            let needed = jobs.iter().any(|job| {
                let sources = job.sources.lock().unwrap();
                sources
                    .iter()
                    .any(|s| s.stored().and_then(|p| spool_entry(&spool, &p)) == Some(name.clone()))
            });
            if !needed {
                let _ = std::fs::remove_dir_all(spool.join(&name));
            }
        }
        let _ = std::fs::remove_dir(&spool);
    }

    /// Removes temporary copies left behind by crashes, unpairing, or expiry.
    pub(crate) fn clean_spool(&self) {
        let _guard = self.spool.lock().unwrap();
        let spool = spool_dir(&self.config.data_dir);
        let Ok(entries) = std::fs::read_dir(&spool) else {
            return;
        };
        let jobs = self.jobs.lock().unwrap().clone();
        let mut kept = std::collections::HashSet::new();
        for job in &jobs {
            for source in job.sources.lock().unwrap().iter() {
                if let Some(name) = source.stored().and_then(|p| spool_entry(&spool, &p)) {
                    kept.insert(name);
                }
            }
        }
        for entry in entries.flatten() {
            if !kept.contains(&entry.file_name()) {
                let path = entry.path();
                let _ = if path.is_dir() {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
            }
        }
        let _ = std::fs::remove_dir(&spool);
    }

    async fn attempt(self: &Arc<Self>, job: &Arc<Job>) -> Result<Delivery, Stop> {
        if let Some(dest) = &job.once {
            if dest.expired() {
                return Err(Stop::Fatal(
                    "Transfer code expired. Ask for a new code.".into(),
                ));
            }
            let conn = tokio::time::timeout(
                crate::engine::DIAL_TIMEOUT,
                crate::engine::connect(&self.endpoint, &dest.addr, proto::ALPN_ONCE),
            )
            .await
            .map_err(anyhow::Error::from)?
            .map_err(|e| {
                if proto::incompatible(&e) {
                    Stop::Fatal(proto::UPDATE_BOTH.into())
                } else {
                    Stop::Link(e.into())
                }
            })?;
            return self.send_over(&conn, job, ACCEPT_TIMEOUT).await;
        }
        if job.spool_expired(crate::continuity::now_ms()) {
            let name = job.info.lock().unwrap().peer_name.clone();
            return Err(Stop::Fatal(spool_expired_error(&name)));
        }
        // A phone that was killed or left the network never says goodbye, so
        // a link from earlier may be dead. Find out quickly and start over.
        if let Some(conn) = self.live(&job.peer) {
            let result = tokio::select! {
                r = self.attempt_on(&conn, job, OLD_LINK_TIMEOUT) => r,
                _ = self.replaced(&conn) => Err(Stop::Link(anyhow!("replaced"))),
            };
            match result {
                Err(Stop::Link(e)) => debug!(id = job.id, "old link failed: {e:#}"),
                result => return result,
            }
        }
        let conn = self.link(job.peer, true).await.map_err(|e| {
            if e.is::<NotPaired>() {
                not_paired(job)
            } else {
                Stop::Link(e)
            }
        })?;
        self.attempt_on(&conn, job, ACCEPT_TIMEOUT).await
    }

    async fn attempt_on(
        self: &Arc<Self>,
        conn: &Connection,
        job: &Arc<Job>,
        patience: Duration,
    ) -> Result<Delivery, Stop> {
        let result = self.send_over(conn, job, patience).await;
        if matches!(result, Err(Stop::Link(_))) {
            if is_not_paired(conn) {
                return Err(not_paired(job));
            }
            self.drop_link(conn);
        }
        result
    }

    async fn send_over(
        self: &Arc<Self>,
        conn: &Connection,
        job: &Arc<Job>,
        patience: Duration,
    ) -> Result<Delivery, Stop> {
        let sources = job.sources.lock().unwrap().clone();
        // Zero-length files can be committed as soon as the offer arrives.
        for source in sources.iter().filter(|s| s.size == 0) {
            source
                .open_checked()
                .map_err(|e| Stop::Fatal(format!("{e:#}")))?;
        }
        let total = sources.iter().map(|s| s.size).sum();
        let request = job.request(&sources, total)?;
        let (send, mut recv) = conn.open_bi().await.map_err(anyhow::Error::from)?;
        let mut send = ResetOnDrop(send, job.clone());
        if let Some(dest) = &job.once {
            send.0
                .write_all(&dest.secret)
                .await
                .map_err(anyhow::Error::from)?;
            match read_reply(&mut recv, Duration::from_secs(3)).await? {
                Msg::Ack => {}
                Msg::Reject { reason, .. } => return Err(Stop::Fatal(reason)),
                _ => return Err(Stop::Fatal("Invalid transfer code".into())),
            }
        }
        if let Msg::Data(data) = &request {
            self.check_takes(&[job.peer], &data.capability)
                .map_err(|e| Stop::Fatal(e.to_string()))?;
        }
        proto::write_msg(&mut send.0, &request).await.map_err(|e| {
            // A new connection cannot fix a frame that is too large to encode.
            if e.is::<WriteError>() {
                Stop::Link(e)
            } else {
                Stop::Fatal(e.to_string())
            }
        })?;
        let inline = matches!(&request, Msg::Data(data) if !data.waits_for_accept());
        let offsets = if inline {
            if sources.is_empty() {
                send.0.finish().map_err(|e| Stop::Link(e.into()))?;
                return delivery(read_reply(&mut recv, patience).await?, true);
            }
            vec![0]
        } else {
            let response = read_reply(&mut recv, patience).await?;
            let Msg::Accept { offsets } = response else {
                // Only Done confirms a previous attempt before we send any bytes.
                if matches!(response, Msg::Done) {
                    job.moved.store(total, Ordering::Relaxed);
                }
                return delivery(response, false);
            };
            match &request {
                Msg::Data(data) if sources.is_empty() => {
                    let bytes =
                        remaining(&data.body, &offsets).map_err(|e| Stop::Fatal(e.to_string()))?;
                    send.0.write_all(bytes).await.map_err(anyhow::Error::from)?;
                    return finish_delivery(&mut send.0, &mut recv).await;
                }
                Msg::Data(_) => split_offset(&sources, &offsets)?,
                _ if !sources.is_empty()
                    && offsets.len() == sources.len()
                    && offsets
                        .iter()
                        .zip(sources.iter())
                        .all(|(o, f)| *o <= f.size) =>
                {
                    offsets
                }
                _ => return Err(Stop::Fatal("Invalid resume offset".into())),
            }
        };
        job.start_progress(offsets.iter().sum());
        job.update(self, |t| {
            t.phase = Phase::Active;
            t.bytes_total = total;
            t.direct = is_direct(conn);
        });

        let (tx, mut rx) = mpsc::channel::<Result<Bytes, String>>(8);
        tokio::task::spawn_blocking(move || {
            for (source, offset) in sources.iter().zip(offsets) {
                if let Err(e) = read_file(source, offset, &tx) {
                    let _ = tx.blocking_send(Err(e));
                    return;
                }
                if tx.is_closed() {
                    return;
                }
            }
        });
        while let Some(chunk) = rx.recv().await {
            let chunk = chunk.map_err(|reason| {
                // There will be no other attempt, so the receiver can let go.
                let _ = send.0.reset(RESET_CANCELLED);
                Stop::Fatal(reason)
            })?;
            let len = chunk.len() as u64;
            if let Err(e) = send.0.write_chunk(chunk).await {
                return Err(match e {
                    WriteError::Stopped(code) if code == RESET_CANCELLED => Stop::Cancelled,
                    // The receiver explains itself before it stops reading.
                    WriteError::Stopped(_) => {
                        match read_reply(&mut recv, Duration::from_secs(3)).await {
                            Ok(Msg::Reject { reason, .. }) => Stop::Fatal(reason),
                            _ => Stop::Link(anyhow!("the other device stopped reading")),
                        }
                    }
                    e => Stop::Link(e.into()),
                });
            }
            job.progress(self, len);
            self.refresh_direct(conn, job);
        }
        finish_delivery(&mut send.0, &mut recv).await
    }

    fn refresh_direct(&self, conn: &Connection, job: &Job) {
        // Only looked at when progress was just reported.
        if job.progress.lock().unwrap().last_emit.elapsed() > Duration::from_millis(20) {
            return;
        }
        let direct = is_direct(conn);
        job.info.lock().unwrap().direct = direct;
    }
}

// One offset counts through the concatenation of all source files.
fn split_offset(sources: &[Source], offsets: &[u64]) -> Result<Vec<u64>, Stop> {
    let [mut left] = *offsets else {
        return Err(Stop::Fatal("Invalid resume offset".into()));
    };
    let skips = sources
        .iter()
        .map(|f| {
            let skip = left.min(f.size);
            left -= skip;
            skip
        })
        .collect();
    if left != 0 {
        return Err(Stop::Fatal("Invalid resume offset".into()));
    }
    Ok(skips)
}

pub(crate) fn remaining<'a>(body: &'a [u8], offsets: &[u64]) -> Result<&'a [u8]> {
    let [offset] = *offsets else {
        bail!("Invalid resume offset")
    };
    body.get(usize::try_from(offset)?..)
        .context("Invalid resume offset")
}

async fn read_reply(recv: &mut RecvStream, patience: Duration) -> Result<Msg, Stop> {
    tokio::time::timeout(patience, proto::read_msg(recv))
        .await
        .map_err(|_| anyhow!("no answer to the offer"))?
        .map_err(cancelled_or_link)
}

async fn finish_delivery(send: &mut SendStream, recv: &mut RecvStream) -> Result<Delivery, Stop> {
    send.finish().map_err(|e| Stop::Link(e.into()))?;
    delivery(
        proto::read_msg(recv).await.map_err(cancelled_or_link)?,
        true,
    )
}

fn delivery(response: Msg, sent: bool) -> Result<Delivery, Stop> {
    match response {
        Msg::Done => Ok(Delivery::Complete),
        Msg::Ack if sent => Ok(Delivery::Complete),
        Msg::Reject {
            code: Some(code), ..
        } if code == proto::CODE_BUSY => Ok(Delivery::Busy),
        Msg::Reject { reason, .. } => Err(Stop::Fatal(reason)),
        _ => Err(Stop::Fatal("The other device answered unexpectedly".into())),
    }
}

fn read_file(
    source: &Source,
    mut offset: u64,
    tx: &mpsc::Sender<Result<Bytes, String>>,
) -> Result<(), String> {
    let file = source.open_checked().map_err(|e| format!("{e:#}"))?;
    while offset < source.size {
        let want = CHUNK.min(usize::try_from(source.size - offset).unwrap_or(CHUNK));
        let mut buf = vec![0u8; want];
        let n = files::read_at(&file, &mut buf, offset)
            .map_err(|e| format!("Could not read {}: {e}", source.name))?;
        if n == 0 {
            return Err(format!("{} changed while it was being sent", source.name));
        }
        buf.truncate(n);
        offset += n as u64;
        // A guest can commit on receipt of the final byte, before FIN.
        if offset == source.size {
            source.check_version(&file).map_err(|e| format!("{e:#}"))?;
        }
        if tx.blocking_send(Ok(buf.into())).is_err() {
            return Ok(());
        }
    }
    Ok(())
}

fn not_paired(job: &Job) -> Stop {
    let name = &job.info.lock().unwrap().peer_name;
    Stop::Fatal(format!(
        "{name} is no longer paired with this device. Pair it again to send files"
    ))
}

fn is_direct(conn: &Connection) -> bool {
    conn.paths().iter().any(|p| p.is_selected() && p.is_ip())
}

/// Tells "the user pressed cancel over there" apart from a broken link.
fn cancelled_or_link(e: anyhow::Error) -> Stop {
    let code = e.chain().find_map(|cause| {
        if let Some(ReadError::Reset(code)) = cause.downcast_ref() {
            return Some(*code);
        }
        match cause.downcast_ref() {
            Some(iroh::endpoint::ReadExactError::ReadError(ReadError::Reset(code))) => Some(*code),
            _ => None,
        }
    });
    if code == Some(RESET_CANCELLED) {
        Stop::Cancelled
    } else {
        Stop::Link(e)
    }
}

/// Dropping a stream finishes it, which would look like a complete transfer.
/// An attempt that ends early has to say so, and whether the user wanted it:
/// after a cancel the receiver discards the partial files, otherwise it keeps
/// them for the next attempt.
struct ResetOnDrop(SendStream, Arc<Job>);
impl Drop for ResetOnDrop {
    fn drop(&mut self) {
        let cancelled = self.1.cancel.is_cancelled();
        // Has no effect once the stream was finished and acknowledged.
        let _ = self.0.reset(if cancelled {
            RESET_CANCELLED
        } else {
            proto::CLOSE_NORMAL
        });
    }
}

// Receiving

impl Inner {
    pub async fn receive(
        self: &Arc<Self>,
        conn: &Connection,
        mut send: SendStream,
        mut recv: RecvStream,
        offer: Offer,
        data: Option<Data>,
    ) -> Result<()> {
        let peer = conn.remote_id();
        if offer.id.is_empty()
            || offer.id.len() > 64
            || !offer
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            bail!("invalid transfer id");
        }
        // Keep the existing path so a file already on disk can resume. New
        // receipts distinguish capabilities even if their senders reuse IDs.
        let key = format!("{}-{}", peer.fmt_short(), offer.id);
        let guest = conn.alpn() == proto::ALPN_ONCE;
        let receipt = if guest {
            format!("once:{peer}:{}", offer.id)
        } else {
            crate::data::receipt(peer, offer.content(), &offer.id)
        };
        let completed = |store: &crate::store::Store| {
            if let Some(data) = &data {
                return self.check_inbox(store, peer, data);
            }
            store
                .completed(offer.content())
                .any(|id| id == &receipt || id == &key)
                .then_some(Msg::Done)
        };
        let (known, peer_name) = {
            let store = self.store.lock().unwrap();
            let name = if guest {
                "Guest".into()
            } else {
                let Some(record) = store.peer(&peer) else {
                    bail!("no longer paired");
                };
                record.name.clone()
            };
            (completed(&store), name)
        };
        if let Some(response) = known {
            return reply(&mut send, &response).await;
        }

        // A retry can arrive on another connection before the first stream
        // finishes. Both attempts must share the same running lock.
        let job = {
            let mut jobs = self.jobs.lock().unwrap();
            let existing = jobs.iter().find(|j| {
                !j.outgoing
                    && j.peer == peer
                    && j.id == offer.id
                    && j.data.lock().unwrap().is_some() == data.is_some()
                    && j.info.lock().unwrap().text.is_some() == offer.text.is_some()
            });
            existing.cloned().unwrap_or_else(|| {
                let job = Job::incoming(peer, peer_name, &offer, data.clone());
                Self::insert_job(&mut jobs, job.clone());
                job
            })
        };
        if job.cancel.is_cancelled() {
            let _ = send.reset(RESET_CANCELLED);
            let _ = recv.stop(RESET_CANCELLED);
            return Ok(());
        }
        let attempt = job.next_attempt();
        // Waits until the previous attempt has flushed what it had.
        let _running = job.running.lock().await;
        let known = completed(&self.store.lock().unwrap());
        if let Some(response) = known {
            return reply(&mut send, &response).await;
        }
        if job.cancel.is_cancelled() {
            let _ = recv.stop(RESET_CANCELLED);
            let _ = send.reset(RESET_CANCELLED);
            job.discard_partial(self);
            job.set_phase(self, Phase::Cancelled);
            return Ok(());
        }

        let work = self.receive_files(conn, &job, &offer, &attempt, &mut send, &mut recv);
        let result = match work.await {
            Err(Stop::Link(_)) if job.cancel.is_cancelled() => Err(Stop::Cancelled),
            other => other,
        };
        match result {
            Ok(saved) => {
                if let Some(data) = data {
                    let response = self
                        .store_data(peer, data, offer.id)
                        .inspect_err(|_| job.set_phase(self, Phase::Waiting))?;
                    if let Msg::Reject { reason, code } = &response {
                        if code.as_deref() == Some(proto::CODE_BUSY) {
                            job.set_phase(self, Phase::Waiting);
                        } else {
                            job.discard_partial(self);
                            job.fail(self, reason.clone());
                        }
                        return reply(&mut send, &response).await;
                    }
                    job.discard_partial(self);
                } else {
                    let mut store = self.store.lock().unwrap();
                    store.complete(offer.content(), &receipt);
                    store.save_logged();
                }
                job.update(self, |t| {
                    t.phase = Phase::Done;
                    t.saved = saved;
                    t.error = None;
                });
                info!(id = job.id, "received");
                reply(&mut send, &Msg::Done).await
            }
            Err(Stop::Cancelled) => {
                let _ = recv.stop(RESET_CANCELLED);
                let _ = send.reset(RESET_CANCELLED);
                job.discard_partial(self);
                job.cancel.cancel();
                job.update(self, |t| t.phase = Phase::Cancelled);
                Ok(())
            }
            Err(Stop::Fatal(reason)) => {
                if data.is_some() {
                    job.discard_partial(self);
                }
                job.fail(self, reason.clone());
                let _ = reply(&mut send, &Msg::reject(reason)).await;
                let _ = recv.stop(proto::CLOSE_NORMAL);
                Ok(())
            }
            Err(Stop::Link(e)) => {
                job.set_phase(self, Phase::Waiting);
                Err(e)
            }
        }
    }

    async fn receive_files(
        self: &Arc<Self>,
        conn: &Connection,
        job: &Arc<Job>,
        offer: &Offer,
        attempt: &CancellationToken,
        send: &mut SendStream,
        recv: &mut RecvStream,
    ) -> Result<Vec<PathBuf>, Stop> {
        if offer.files.is_empty() {
            return Ok(Vec::new());
        }
        for file in &offer.files {
            files::sanitize(&file.path).map_err(|e| Stop::Fatal(format!("{e:#}")))?;
        }
        let inbox = job.data.lock().unwrap().is_some();
        let dir = job.partial_dir(self);
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        if inbox {
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        }
        builder
            .create(&dir)
            .map_err(|e| Stop::Fatal(format!("Could not receive data: {e}")))?;
        // A paired body has one contiguous resume point, even when a
        // typed handler splits the bytes across several local files.
        let guest = conn.alpn() == proto::ALPN_ONCE;
        let mut resume = !offer.eager;
        let offsets: Vec<u64> = offer
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                if !resume {
                    return 0;
                }
                let have = match std::fs::metadata(dir.join(i.to_string())) {
                    Ok(m) if m.len() <= f.size => m.len(),
                    _ => 0,
                };
                resume = guest || have == f.size;
                have
            })
            .collect();
        let total = offer
            .files
            .iter()
            .map(|f| f.size)
            .fold(0, u64::saturating_add);
        let have: u64 = offsets.iter().sum();
        let missing = total.saturating_sub(have);
        if files::free_space(&dir).is_some_and(|free| free < missing.saturating_add(SPACE_MARGIN)) {
            return Err(Stop::Fatal(
                "There is not enough free space on the receiving device".into(),
            ));
        }

        job.start_progress(have);
        job.update(self, |t| {
            t.phase = Phase::Active;
            t.error = None;
            t.direct = is_direct(conn);
        });
        if !offer.eager {
            proto::write_msg(
                send,
                &Msg::Accept {
                    offsets: if guest { offsets.clone() } else { vec![have] },
                },
            )
            .await?;
        }

        let (tx, rx) = mpsc::channel::<Vec<Bytes>>(32);
        let parts: Vec<_> = offer
            .files
            .iter()
            .zip(offsets)
            .map(|(file, offset)| (file.size, offset, file.mtime))
            .collect();
        let writer = {
            let dir = dir.clone();
            tokio::task::spawn_blocking(move || write_files(&dir, &parts, rx, inbox))
        };
        let mut left = missing;
        let read = async {
            let mut bufs = vec![Bytes::new(); 64];
            while left > 0 {
                let n = match recv.read_many_chunks(&mut bufs).await {
                    Ok(Some(n)) => n,
                    Ok(None) => return Err(Stop::Link(anyhow!("the stream ended early"))),
                    Err(ReadError::Reset(code)) if code == RESET_CANCELLED => {
                        return Err(Stop::Cancelled);
                    }
                    Err(e) => return Err(Stop::Link(e.into())),
                };
                let batch: Vec<Bytes> = bufs[..n].iter_mut().map(std::mem::take).collect();
                let len = batch.iter().map(|b| b.len() as u64).sum::<u64>();
                if len > left {
                    return Err(Stop::Fatal(
                        "The other device sent more than it announced".into(),
                    ));
                }
                left -= len;
                if tx.send(batch).await.is_err() {
                    // The writer has the reason.
                    break;
                }
                job.progress(self, len);
                self.refresh_direct(conn, job);
            }
            if !guest {
                // Stay in ordered mode. The last batch can already contain FIN.
                match tokio::time::timeout(ACCEPT_TIMEOUT, recv.read_chunk(1)).await {
                    Ok(Ok(None)) => {}
                    Ok(Ok(Some(_))) => return Err(Stop::Fatal("Unexpected trailing bytes".into())),
                    Ok(Err(ReadError::Reset(code))) if code == RESET_CANCELLED => {
                        return Err(Stop::Cancelled);
                    }
                    Ok(Err(e)) => return Err(Stop::Link(e.into())),
                    Err(_) => return Err(Stop::Link(anyhow!("the stream did not finish"))),
                }
            }
            Ok(())
        };
        let read = tokio::select! {
            biased;
            _ = job.cancel.cancelled() => Err(Stop::Cancelled),
            _ = self.shutdown.cancelled() => Err(Stop::Link(anyhow!("shutting down"))),
            _ = attempt.cancelled() => Err(Stop::Link(anyhow!("replaced by a newer attempt"))),
            r = read => r,
        };
        drop(tx);
        let written = writer.await.context("writer stopped").map_err(Stop::Link)?;
        read?;
        written.map_err(|e| Stop::Fatal(format!("Could not save the files: {e}")))?;

        if inbox {
            return Ok(Vec::new());
        }
        let (download_dir, files) = (self.config.download_dir.clone(), offer.files.clone());
        tokio::task::spawn_blocking(move || files::commit(&download_dir, &dir, &files))
            .await
            .context("saving stopped")
            .map_err(Stop::Link)?
            .map_err(|e| Stop::Fatal(format!("{e:#}")))
    }
}

pub(crate) async fn reply(send: &mut SendStream, msg: &Msg) -> Result<()> {
    proto::write_msg(send, msg).await?;
    send.finish()?;
    // Dropping the stream is fine, but the engine may shut down right after.
    let _ = tokio::time::timeout(Duration::from_secs(5), send.stopped()).await;
    Ok(())
}

/// Splits the byte stream back into files. Ends early without an error when
/// the sender goes away; what arrived is flushed and counts for the next try.
fn write_files(
    dir: &Path,
    files: &[(u64, u64, Option<u64>)],
    mut rx: mpsc::Receiver<Vec<Bytes>>,
    durable: bool,
) -> std::io::Result<()> {
    let mut queue = std::collections::VecDeque::<Bytes>::new();
    for (index, &(size, offset, mtime)) in files.iter().enumerate() {
        let file = File::options()
            .create(true)
            .write(true)
            .truncate(false)
            .open(dir.join(index.to_string()))?;
        file.set_len(offset)?;
        let mut left = size - offset;
        let mut out = BufWriter::with_capacity(1024 * 1024, file);
        std::io::Seek::seek(&mut out, std::io::SeekFrom::Start(offset))?;
        while left > 0 {
            let Some(mut chunk) = queue.pop_front() else {
                match rx.blocking_recv() {
                    Some(batch) => {
                        queue.extend(batch);
                        continue;
                    }
                    None => return out.flush(),
                }
            };
            let part = if chunk.len() as u64 > left {
                let part = chunk.split_to(left as usize);
                queue.push_front(chunk);
                part
            } else {
                chunk
            };
            out.write_all(&part)?;
            left -= part.len() as u64;
        }
        out.flush()?;
        // A filesystem that cannot represent the sender's date can still save the file.
        if let Some(time) = mtime.and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s))) {
            let _ = out.get_ref().set_modified(time);
        }
        if durable {
            out.get_ref().sync_all()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::{paired_engines, raw_data};

    #[test]
    fn estimates_exclude_the_resume_offset_and_smooth_short_bursts() {
        let (a, b) = (100_000, 10_000);
        let mut sample = Progress::new(a);
        let start = sample.sample;
        sample.record(start + Duration::from_millis(250), a + b / 4);
        assert!(sample.rate.is_none());
        sample.record(start + Duration::from_secs(1), a + b);
        assert_eq!(sample.rate, Some(b));
        sample.record(start + Duration::from_secs(2), a + 5 * b);
        assert_eq!(sample.rate, Some(2 * b));
        sample.record(start + Duration::from_secs(12), a + 6 * b);
        assert_eq!(sample.rate, Some(b / 10));
    }

    #[test]
    fn an_in_place_edit_stops_the_stream_before_the_final_chunk() {
        use std::io::{Seek, SeekFrom};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("video");
        let mut file = File::create(&path).unwrap();
        file.set_len(5 * CHUNK as u64).unwrap();
        let source = Source::open(&path, "video".into()).unwrap();
        // Hold the reader behind a full channel until after the edit.
        let (tx, mut rx) = mpsc::channel(1);
        let reader = std::thread::spawn(move || read_file(&source, 0, &tx));
        assert_eq!(rx.blocking_recv().unwrap().unwrap().len(), CHUNK);
        file.seek(SeekFrom::End(-1)).unwrap();
        file.write_all(&[1]).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        let mut delivered = CHUNK;
        while let Some(bytes) = rx.blocking_recv() {
            delivered += bytes.unwrap().len();
        }
        assert!(reader.join().unwrap().unwrap_err().contains("changed"));
        assert!(delivered < 5 * CHUNK);
    }

    #[test]
    fn only_done_can_confirm_a_stream_before_sending_its_body() {
        assert!(matches!(delivery(Msg::Ack, false), Err(Stop::Fatal(_))));
        assert!(matches!(delivery(Msg::Done, false), Ok(Delivery::Complete)));
        assert!(matches!(delivery(Msg::Ack, true), Ok(Delivery::Complete)));
    }

    #[test]
    fn spool_expiry_handles_boundary_and_clock_jumps() {
        let now = 10 * SPOOL_MAX_AGE_MS;
        assert!(!spool_expired(now - SPOOL_MAX_AGE_MS + 1, now));
        assert!(spool_expired(now - SPOOL_MAX_AGE_MS, now));
        // A clock jumping backward must not expire a fresh copy.
        assert!(!spool_expired(now + 60_000, now));
    }

    #[test]
    fn spool_entry_matches_relative_spool_against_absolute_paths() {
        let cwd = std::env::current_dir().unwrap();
        let dir = tempfile::tempdir_in(&cwd).unwrap();
        let rel_spool = dir.path().strip_prefix(&cwd).unwrap().join("spool");
        let abs_file = dir.path().join("spool/import/item.bin");
        std::fs::create_dir_all(abs_file.parent().unwrap()).unwrap();
        std::fs::write(&abs_file, b"ok").unwrap();
        assert_eq!(
            spool_entry(&rel_spool, &abs_file),
            Some(std::ffi::OsString::from("import"))
        );
        let outside = dir.path().join("other/item.bin");
        assert_eq!(spool_entry(&rel_spool, &outside), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_retries_are_scoped_to_the_capability() {
        let (a, b, _home) = paired_engines(crate::DeviceKind::Laptop).await;
        let conn = a.inner.link(b.id(), false).await.unwrap();
        let text = Data::new(content::TEXT, "same-id".into(), b"once".to_vec());
        let frame = serde_json::to_value(Msg::Data(text)).unwrap();
        let replies = tokio::join!(
            raw_data(&conn, frame.clone(), b"once"),
            raw_data(&conn, frame, b"once")
        );
        assert!(matches!(replies, (Msg::Done, Msg::Done)));
        assert_eq!(b.transfers().len(), 1);

        let mut file = Data::stream(content::FILE, "same-id".into(), 0);
        file.metadata = serde_json::json!([{"path":"empty","size":0}]);
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        proto::write_msg(&mut send, &Msg::Data(file)).await.unwrap();
        assert!(
            matches!(read_reply(&mut recv, Duration::from_secs(3)).await, Ok(Msg::Accept { offsets }) if offsets == [0])
        );
        send.finish().unwrap();
        assert!(matches!(
            read_reply(&mut recv, Duration::from_secs(3)).await,
            Ok(Msg::Done)
        ));
        assert!(b.download_dir().join("empty").is_file());
        assert_eq!(b.transfers().len(), 2);
        a.shutdown().await;
        b.shutdown().await;
    }
}
