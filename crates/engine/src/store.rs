//! What a device remembers: its key, its peers, and transfers still to deliver.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use iroh::{EndpointAddr, EndpointId, SecretKey};
use serde::{Deserialize, Serialize};

use crate::{
    Peer,
    mesh::{Revocation, Vouch},
    proto::{DeviceInfo, DeviceKind, Features, WakeTarget, content},
    wake,
};

const RECEIPTS_PER_NAME: usize = 256;
const MAX_RECEIPTS: usize = 1024;
type Receipts = BTreeMap<String, VecDeque<String>>;

fn read_receipts<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Receipts, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        ByName(Receipts),
        Legacy(Vec<String>),
    }

    let old = match Saved::deserialize(from)? {
        Saved::ByName(receipts) => return Ok(receipts),
        Saved::Legacy(ids) => ids,
    };
    let mut receipts = Receipts::new();
    let start = old.len().saturating_sub(RECEIPTS_PER_NAME);
    for id in old.into_iter().skip(start) {
        let name = if let Some(name) = id.strip_prefix("data:").and_then(|s| s.split(':').nth(1)) {
            name
        } else if id.starts_with("action-") {
            content::NOTIFICATION_ACTION
        } else {
            // Older file and text deliveries shared untyped IDs.
            receipts
                .entry(content::FILE.into())
                .or_default()
                .push_back(id.clone());
            content::TEXT
        };
        receipts.entry(name.into()).or_default().push_back(id);
    }
    Ok(receipts)
}

/// A full queue evicts its own oldest receipt. At the global limit, evict
/// from the largest queue so a busy capability doesn't crowd out quiet ones.
fn evict_receipt(receipts: &mut Receipts, name: &str) -> Option<(String, String)> {
    if let Some(ids) = receipts.get_mut(name)
        && ids.len() >= RECEIPTS_PER_NAME
    {
        return Some((name.into(), ids.pop_front()?));
    }
    if receipts.values().map(VecDeque::len).sum::<usize>() < MAX_RECEIPTS {
        return None;
    }
    let (largest, ids) = receipts.iter_mut().max_by_key(|(_, ids)| ids.len())?;
    let largest = largest.clone();
    let id = ids.pop_front()?;
    if ids.is_empty() {
        receipts.remove(&largest);
    }
    Some((largest, id))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerVersion {
    #[default]
    Unknown,
    Legacy,
    Release(String),
    Incompatible,
}

impl PeerVersion {
    pub fn from_greeting(version: Option<&str>) -> Self {
        match version {
            None => Self::Legacy,
            Some(v)
                if !v.is_empty()
                    && v.len() <= 48
                    && v.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c)) =>
            {
                Self::Release(v.to_owned())
            }
            _ => Self::Unknown,
        }
    }

    pub fn note(&self) -> String {
        let local = env!("CARGO_PKG_VERSION");
        match self {
            Self::Release(v) if v != local => format!("Selo {v} · This device has {local}"),
            Self::Legacy => "Older version of Selo".into(),
            Self::Incompatible => "Update Selo on both devices to reconnect".into(),
            _ => String::new(),
        }
    }
}

/// Only app identities are kept, never notification contents.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NotificationApps {
    pub block_new: bool,
    pub apps: BTreeMap<String, (String, bool)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerRecord {
    pub id: EndpointId,
    pub name: String,
    pub kind: DeviceKind,
    #[serde(default)]
    pub version: PeerVersion,
    #[serde(default)]
    pub last_seen_ms: Option<u64>,
    pub addr: EndpointAddr,
    #[serde(default)]
    pub wake: Option<WakeTarget>,
    /// This peer has our current wake target.
    #[serde(default)]
    pub informed: bool,
    /// Counts how often it was paired after having been removed.
    #[serde(default = "first_generation")]
    pub generation: u64,
    /// This peer knows everything we know about the mesh.
    #[serde(default)]
    pub mesh_synced: bool,
    /// What we send to this peer automatically.
    #[serde(default)]
    pub share: Features,
    /// Last advertised list. A missing list grants no capabilities.
    #[serde(default)]
    pub receives: Option<BTreeSet<String>>,
    #[serde(default)]
    pub mark: Option<String>,
    #[serde(default)]
    pub notification_apps: NotificationApps,
}

fn first_generation() -> u64 {
    1
}

impl PeerRecord {
    pub fn new(id: EndpointId, device: DeviceInfo, generation: u64) -> Self {
        Self {
            id,
            name: clean_name(&device.name),
            kind: device.kind,
            // An introduction from a third device is not a direct greeting.
            version: PeerVersion::Unknown,
            last_seen_ms: None,
            addr: EndpointAddr {
                id,
                addrs: device.addr.addrs,
            },
            wake: device.wake,
            informed: true,
            generation,
            mesh_synced: false,
            share: Features::default(),
            receives: device.receives,
            mark: device.mark,
            notification_apps: NotificationApps::default(),
        }
    }

    pub fn takes_all(&self) -> BTreeSet<String> {
        self.receives.clone().unwrap_or_default()
    }

    /// Whether this peer takes `content` right now, as far as we know.
    pub fn takes(&self, content: &str) -> bool {
        self.receives
            .as_ref()
            .is_some_and(|names| names.contains(content))
    }

    pub fn device(&self) -> DeviceInfo {
        DeviceInfo {
            name: self.name.clone(),
            kind: self.kind,
            version: None,
            addr: self.addr.clone(),
            wake: self.wake.clone(),
            receives: self.receives.clone(),
            mark: self.mark.clone(),
        }
    }
}

pub fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Keep file failures visible without retaining content or retrying the send.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedSend {
    pub id: String,
    pub peer: EndpointId,
    pub peer_name: String,
    pub names: Vec<String>,
    pub file_count: usize,
    pub error: String,
}

/// An outgoing transfer that survives a restart.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Queued {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub once: Option<crate::once::Destination>,
    pub id: String,
    pub peer: EndpointId,
    #[serde(default)]
    pub files: Vec<QueuedFile>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<crate::proto::Data>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spooled_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedFile {
    #[serde(default)]
    pub version: Option<crate::files::FileVersion>,
    pub path: PathBuf,
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<iroh::RelayUrl>,
    /// Set when the user picks a name; otherwise the system name is used.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub peers: Vec<PeerRecord>,
    #[serde(default)]
    pub queue: Vec<Queued>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inbox: Vec<crate::data::StoredData>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_sends: Vec<FailedSend>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claims: Vec<crate::once::Claim>,
    /// Ids of received transfers, so a sender that missed our confirmation
    /// does not deliver twice.
    #[serde(
        default,
        deserialize_with = "read_receipts",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    completed: Receipts,
    #[serde(default)]
    pub vapid_pkcs8: Option<String>,
    #[serde(default)]
    pub wake: Option<WakeTarget>,
    #[serde(default)]
    pub mesh_id: Option<String>,
    #[serde(default = "first_generation")]
    pub own_generation: u64,
    #[serde(default)]
    pub vouches: Vec<Vouch>,
    #[serde(default)]
    pub revocations: Vec<Revocation>,
    #[serde(default)]
    pub features: Features,
}

impl Default for State {
    fn default() -> Self {
        // The same defaults as for fields missing from an older file.
        serde_json::from_str("{}").expect("every field has a default")
    }
}

impl State {
    /// Removes a peer. It could still wake us with the old key, so everyone
    /// else gets a new one.
    pub fn forget(&mut self, id: &EndpointId) -> bool {
        let before = self.peers.len();
        self.peers.retain(|p| p.id != *id);
        if self.peers.len() == before {
            return false;
        }
        if self.wake.take().is_some() {
            self.vapid_pkcs8 = None;
            self.peers.iter_mut().for_each(|p| p.informed = false);
        }
        true
    }
}

pub struct Store {
    path: PathBuf,
    pub state: State,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("state.json");
        let state = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is damaged", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        Ok(Self { path, state })
    }

    pub fn save(&self) -> Result<()> {
        write_private(&self.path, &serde_json::to_vec_pretty(&self.state)?)
    }

    /// Saves, and only logs a failure: the in-memory state stays correct.
    pub fn save_logged(&self) {
        if let Err(e) = self.save() {
            tracing::error!("could not save state: {e:#}");
        }
    }

    pub fn peer(&self, id: &EndpointId) -> Option<&PeerRecord> {
        self.state.peers.iter().find(|p| p.id == *id)
    }

    pub fn peer_mut(&mut self, id: &EndpointId) -> Option<&mut PeerRecord> {
        self.state.peers.iter_mut().find(|p| p.id == *id)
    }

    /// Adds a peer, or replaces what we knew about it.
    pub fn put_peer(&mut self, id: EndpointId, device: DeviceInfo) -> Peer {
        let version = PeerVersion::from_greeting(device.version.as_deref());
        let mut record = self.state.record(id, device);
        record.version = version;
        record.last_seen_ms = Some(crate::continuity::now_ms());
        if let Some(old) = self.peer(&id) {
            record.share = old.share;
            record.notification_apps = old.notification_apps.clone();
        }
        let peer = Peer {
            id,
            name: record.name.clone(),
            kind: record.kind,
            connected: false,
            // Nobody can pair with an installation that is gone.
            same_hardware: false,
            last_seen_ms: record.last_seen_ms,
            version_note: record.version.note(),
            share: record.share,
            receives: record.takes_all(),
            battery: None,
            media: None,
            ring: None,
        };
        self.state.peers.retain(|p| p.id != id);
        self.state.peers.push(record);
        peer
    }

    /// Peers that lack our current wake target.
    pub fn uninformed(&self) -> impl Iterator<Item = &PeerRecord> {
        let wakeable = self.state.wake.is_some();
        self.state
            .peers
            .iter()
            .filter(move |p| wakeable && !p.informed)
    }

    pub fn completed(&self, name: &str) -> impl DoubleEndedIterator<Item = &String> {
        self.state.completed.get(name).into_iter().flatten()
    }

    /// Return the displaced receipt so a failed inbox save can be rolled back.
    pub fn complete(&mut self, name: &str, id: &str) -> Option<(String, String)> {
        let all = &mut self.state.completed;
        let removed = evict_receipt(all, name);
        all.entry(name.into()).or_default().push_back(id.into());
        removed
    }

    pub fn complete_and_save(&mut self, name: &str, id: &str) -> Result<()> {
        let removed = self.complete(name, id);
        self.save().inspect_err(|_| {
            let all = &mut self.state.completed;
            let ids = all.get_mut(name).unwrap();
            ids.pop_back();
            if ids.is_empty() {
                all.remove(name);
            }
            if let Some((other, id)) = removed {
                all.entry(other).or_default().push_front(id);
            }
        })
    }

    pub fn vapid(&mut self) -> Result<String> {
        if let Some(key) = &self.state.vapid_pkcs8 {
            return Ok(key.clone());
        }
        let key = wake::generate_vapid()?;
        self.state.vapid_pkcs8 = Some(key.clone());
        self.save()?;
        Ok(key)
    }
}

pub fn load_or_create_key(dir: &Path) -> Result<SecretKey> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("identity.key");
    match std::fs::read(&path) {
        Ok(bytes) => {
            let bytes: [u8; 32] = bytes
                .try_into()
                .map_err(|_| anyhow::anyhow!("{} is damaged", path.display()))?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = SecretKey::generate();
            write_private(&path, &key.to_bytes())?;
            Ok(key)
        }
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Replaces a file atomically, readable only by the current user.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequent_updates_only_rotate_their_own_receipts() {
        let home = tempfile::tempdir().unwrap();
        let mut store = Store::open(home.path()).unwrap();
        let quiet = [
            content::FILE,
            content::TEXT,
            content::NOTIFICATION_ACTION,
            "notes",
        ];
        for name in quiet {
            store.complete(name, "first");
        }
        for i in 0..=RECEIPTS_PER_NAME {
            store.complete("progress", &i.to_string());
        }
        store.save().unwrap();
        let reopened = Store::open(home.path()).unwrap();
        assert_eq!(reopened.state.completed, store.state.completed);
        for name in quiet {
            assert!(reopened.completed(name).eq(["first"]));
        }
        assert_eq!(reopened.completed("progress").count(), RECEIPTS_PER_NAME);
        assert!(
            reopened
                .completed("progress")
                .next()
                .is_some_and(|id| id == "1")
        );
    }

    #[test]
    fn changing_names_still_bounds_the_total_and_discards_empty_buckets() {
        let home = tempfile::tempdir().unwrap();
        let mut store = Store::open(home.path()).unwrap();
        for i in 0..RECEIPTS_PER_NAME {
            store.complete("progress", &i.to_string());
        }
        for i in RECEIPTS_PER_NAME..=MAX_RECEIPTS {
            store.complete(&format!("reader-{i}"), "first");
        }
        assert!(
            store
                .completed("progress")
                .next()
                .is_some_and(|id| id == "1")
        );
        for i in 0..MAX_RECEIPTS {
            store.complete(&format!("other-{i}"), "first");
        }
        let all = &store.state.completed;
        assert_eq!(all.values().map(VecDeque::len).sum::<usize>(), MAX_RECEIPTS);
        assert!(all.values().all(|ids| !ids.is_empty()));
    }

    #[test]
    fn a_failed_save_restores_any_receipt_it_displaced() {
        let home = tempfile::tempdir().unwrap();
        let mut store = Store::open(home.path()).unwrap();
        for i in 0..MAX_RECEIPTS {
            store.complete(&format!("group-{}", i / RECEIPTS_PER_NAME), &i.to_string());
        }
        let before = store.state.completed.clone();
        store.path = home.path().join("missing/state.json");
        for name in ["group-0", "new"] {
            assert!(store.complete_and_save(name, "next").is_err());
            assert_eq!(store.state.completed, before);
        }
    }

    #[test]
    fn old_receipts_survive_the_first_save_and_restart() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("state.json"),
            br#"{"completed":["peer-id","once:peer:id","action-peer-button","data:peer:file:id","data:peer:progress:id:hash"]}"#,
        ).unwrap();
        let store = Store::open(home.path()).unwrap();
        store.save().unwrap();
        let store = Store::open(home.path()).unwrap();
        assert!(store.completed(content::FILE).eq([
            "peer-id",
            "once:peer:id",
            "data:peer:file:id"
        ]));
        assert!(
            store
                .completed(content::TEXT)
                .eq(["peer-id", "once:peer:id"])
        );
        assert!(
            store
                .completed(content::NOTIFICATION_ACTION)
                .eq(["action-peer-button"])
        );
        assert!(
            store
                .completed("progress")
                .eq(["data:peer:progress:id:hash"])
        );
    }
}
