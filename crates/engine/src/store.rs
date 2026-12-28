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

const REMEMBER_COMPLETED: usize = 256;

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
    pub private_clipboard: bool,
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
    /// What this peer told us it wants to receive.
    #[serde(default)]
    pub accepts: Features,
    /// The same in full. Absent if it runs an older version.
    #[serde(default)]
    pub receives: Option<BTreeSet<String>>,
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
            private_clipboard: false,
            addr: EndpointAddr {
                id,
                addrs: device.addr.addrs,
            },
            wake: device.wake,
            informed: true,
            generation,
            mesh_synced: false,
            share: Features::default(),
            accepts: device.accepts.unwrap_or_default(),
            receives: device.receives,
            notification_apps: NotificationApps::default(),
        }
    }

    pub fn takes_all(&self) -> BTreeSet<String> {
        self.receives.clone().unwrap_or_else(|| {
            let basic = content::BASIC.iter().filter(|c| self.accepts.allow(c));
            basic.map(|&c| c.to_owned()).collect()
        })
    }

    /// Whether this peer takes `content` right now, as far as we know.
    pub fn takes(&self, content: &str) -> bool {
        self.takes_all().contains(content)
    }

    pub fn device(&self) -> DeviceInfo {
        DeviceInfo {
            name: self.name.clone(),
            kind: self.kind,
            version: None,
            private_clipboard: false,
            addr: self.addr.clone(),
            wake: self.wake.clone(),
            accepts: Some(self.accepts),
            receives: self.receives.clone(),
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
    pub failed_sends: Vec<FailedSend>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claims: Vec<crate::once::Claim>,
    /// Ids of received transfers, so a sender that missed our confirmation
    /// does not deliver twice.
    #[serde(default)]
    pub completed: VecDeque<String>,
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
    /// What we last told the others that we take.
    #[serde(default)]
    pub receives: Option<BTreeSet<String>>,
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
        let private_clipboard = device.private_clipboard;
        let mut record = self.state.record(id, device);
        record.private_clipboard = private_clipboard;
        record.version = version;
        if let Some(old) = self.peer(&id) {
            record.share = old.share;
            record.notification_apps = old.notification_apps.clone();
        }
        let peer = Peer {
            id,
            name: record.name.clone(),
            kind: record.kind,
            connected: false,
            version_note: record.version.note(),
            share: record.share,
            receives: record.takes_all(),
            battery: None,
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

    pub fn complete(&mut self, id: &str) {
        self.state.completed.push_back(id.to_owned());
        while self.state.completed.len() > REMEMBER_COMPLETED {
            self.state.completed.pop_front();
        }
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
