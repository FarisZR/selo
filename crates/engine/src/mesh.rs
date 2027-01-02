//! Trust between all devices of one person.
//!
//! Devices that paired by QR code vouch for each other with their device key.
//! A device trusts whoever it reaches from its own vouches, so scanning one
//! code introduces a new device to all others without a server. A revocation
//! undoes that everywhere: it cancels every vouch up to its generation, and
//! only pairing again by hand creates a higher one. Clocks play no part.
//! A device that leaves signs its own revocation.

use std::collections::HashSet;

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use iroh::{EndpointId, SecretKey, Signature};
use serde::{Deserialize, Serialize};

use crate::{
    proto::DeviceInfo,
    store::{PeerRecord, State},
};

const MAX_HOPS: usize = 8;
/// Far more than anyone owns, and few enough to verify for a stranger.
const MAX_STATEMENTS: usize = 1024;

const VOUCH: &[u8] = b"selo-vouch-v1\0";
const REVOKE: &[u8] = b"selo-revoke-v1\0";

/// "`subject` belongs to this mesh", signed by `voucher`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vouch {
    pub mesh_id: String,
    pub subject: EndpointId,
    pub voucher: EndpointId,
    pub generation: u64,
    pub sig: String,
}

/// "`target` was removed", signed by `by`. Outweighs every vouch for it with
/// the same or a lower generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revocation {
    pub mesh_id: String,
    pub target: EndpointId,
    pub generation: u64,
    pub by: EndpointId,
    pub sig: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshMember {
    pub id: EndpointId,
    pub device: DeviceInfo,
    /// For devices that have not met this member themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vouch: Option<Vouch>,
}

/// Everything a device knows about its mesh.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MeshSync {
    pub mesh_id: String,
    #[serde(default)]
    pub members: Vec<MeshMember>,
    /// Those not attached to a member.
    #[serde(default)]
    pub vouches: Vec<Vouch>,
    #[serde(default)]
    pub revocations: Vec<Revocation>,
}

impl Vouch {
    pub fn new(key: &SecretKey, mesh_id: &str, subject: EndpointId, generation: u64) -> Self {
        let voucher = key.public();
        Self {
            mesh_id: mesh_id.to_owned(),
            subject,
            voucher,
            generation,
            sig: sign(
                key,
                &statement(VOUCH, mesh_id, &subject, &voucher, generation),
            ),
        }
    }

    pub fn verify(&self) -> bool {
        let signed = statement(
            VOUCH,
            &self.mesh_id,
            &self.subject,
            &self.voucher,
            self.generation,
        );
        verify(&self.voucher, &signed, &self.sig)
    }
}

impl Revocation {
    pub fn new(key: &SecretKey, mesh_id: &str, target: EndpointId, generation: u64) -> Self {
        let by = key.public();
        Self {
            mesh_id: mesh_id.to_owned(),
            target,
            generation,
            by,
            sig: sign(key, &statement(REVOKE, mesh_id, &target, &by, generation)),
        }
    }

    pub fn verify(&self) -> bool {
        let signed = statement(
            REVOKE,
            &self.mesh_id,
            &self.target,
            &self.by,
            self.generation,
        );
        verify(&self.by, &signed, &self.sig)
    }
}

impl MeshSync {
    fn all_vouches(&self) -> impl Iterator<Item = &Vouch> {
        self.vouches
            .iter()
            .chain(self.members.iter().filter_map(|m| m.vouch.as_ref()))
    }

    /// Only the signed statements. Members carry wake-up keys, which are not
    /// for a device that has yet to prove that it belongs here.
    pub fn without_members(mut self) -> Self {
        let vouches = self.members.drain(..).filter_map(|m| m.vouch);
        self.vouches.extend(vouches);
        self
    }
}

fn statement(
    domain: &[u8],
    mesh_id: &str,
    about: &EndpointId,
    by: &EndpointId,
    generation: u64,
) -> Vec<u8> {
    [
        domain,
        mesh_id.as_bytes(),
        b"\0",
        about.as_bytes(),
        by.as_bytes(),
        &generation.to_be_bytes(),
    ]
    .concat()
}

fn sign(key: &SecretKey, statement: &[u8]) -> String {
    BASE64URL_NOPAD.encode(&key.sign(statement).to_bytes())
}

fn verify(by: &EndpointId, statement: &[u8], sig: &str) -> bool {
    BASE64URL_NOPAD
        .decode(sig.as_bytes())
        .ok()
        .and_then(|bytes| Signature::try_from(bytes.as_slice()).ok())
        .is_some_and(|sig| by.verify(statement, &sig).is_ok())
}

/// What merging someone's knowledge did.
#[derive(Debug, Default)]
pub struct Applied {
    /// There is something to pass on.
    pub changed: bool,
    pub added: bool,
    pub removed: Vec<EndpointId>,
}

impl State {
    /// Everyone reachable from our own vouches, including ourselves.
    fn trusted(&self, me: EndpointId, offered: &[Vouch]) -> HashSet<EndpointId> {
        let mut trusted = HashSet::from([me]);
        for _ in 0..MAX_HOPS {
            let next: Vec<_> = self
                .vouches
                .iter()
                .chain(offered)
                .filter(|v| {
                    trusted.contains(&v.voucher)
                        && !trusted.contains(&v.subject)
                        && v.generation > self.revoked(&v.subject)
                })
                .map(|v| v.subject)
                .collect();
            if next.is_empty() {
                break;
            }
            trusted.extend(next);
        }
        trusted
    }

    pub fn is_member(&self, me: EndpointId, id: &EndpointId) -> bool {
        self.trusted(me, &[]).contains(id)
    }

    /// Members that may not know everything we know.
    pub fn unsynced(&self, me: EndpointId) -> Vec<EndpointId> {
        let trusted = self.trusted(me, &[]);
        self.peers
            .iter()
            .filter(|p| !p.mesh_synced && trusted.contains(&p.id))
            .map(|p| p.id)
            .collect()
    }

    /// The highest generation of `id` that was revoked, 0 if none.
    pub fn revoked(&self, id: &EndpointId) -> u64 {
        self.revocations
            .iter()
            .filter(|r| r.target == *id)
            .map(|r| r.generation)
            .max()
            .unwrap_or(0)
    }

    /// The generation in which `id` is, or would be, paired.
    pub fn generation(&self, id: &EndpointId) -> u64 {
        self.vouches
            .iter()
            .filter(|v| v.subject == *id)
            .map(|v| v.generation)
            .max()
            .unwrap_or(0)
            .max(self.revoked(id).saturating_add(1))
    }

    /// Whether we share a mesh with anyone but `other`.
    fn is_populated(&self, me: EndpointId, other: &EndpointId) -> bool {
        let trusted = self.trusted(me, &[]);
        self.peers
            .iter()
            .any(|p| p.id != *other && trusted.contains(&p.id))
    }

    /// The mesh to tell the host about when pairing: only one with others in
    /// it is worth keeping.
    pub fn populated_mesh(&self, me: EndpointId, host: &EndpointId) -> Option<String> {
        self.mesh_id.clone().filter(|_| self.is_populated(me, host))
    }

    pub fn ensure_mesh(&mut self) -> &str {
        self.mesh_id
            .get_or_insert_with(|| HEXLOWER.encode(&rand::random::<[u8; 32]>()))
    }

    fn enter_mesh(&mut self, mesh_id: &str) {
        self.mesh_id = Some(mesh_id.to_owned());
        self.own_generation = 1;
        self.vouches.clear();
        self.revocations.clear();
    }

    /// Host side of a pairing. A member that comes without the mesh has left
    /// it, and we may yet hear of that. Only a higher generation outranks it.
    /// False if the two belong to different meshes
    /// and trust only each other.
    pub fn vouch_for_joiner(
        &mut self,
        key: &SecretKey,
        joiner: EndpointId,
        their_mesh: Option<&str>,
    ) -> bool {
        self.ensure_mesh();
        if let Some(theirs) = their_mesh
            && self.mesh_id.as_deref() != Some(theirs)
        {
            if self.is_populated(key.public(), &joiner) || !is_mesh_id(theirs) {
                return false;
            }
            // A new device showed its code to one that already has a mesh.
            self.enter_mesh(theirs);
        }
        let returns = their_mesh.is_none() && self.is_member(key.public(), &joiner);
        self.vouch_for(key, joiner, self.generation(&joiner) + u64::from(returns));
        true
    }

    /// The other side. The host is vouched for as well, or devices that meet
    /// it later through us would have no reason to trust it.
    pub fn vouch_for_host(&mut self, key: &SecretKey, host: EndpointId, sync: &MeshSync) -> bool {
        if self.mesh_id.as_ref() != Some(&sync.mesh_id) {
            if self.is_populated(key.public(), &host) || !is_mesh_id(&sync.mesh_id) {
                return false;
            }
            self.enter_mesh(&sync.mesh_id);
        }
        // It may have been removed and paired again before we came.
        let revoked = sync
            .revocations
            .iter()
            .filter(|r| r.target == host && r.mesh_id == sync.mesh_id && r.verify())
            .map(|r| r.generation)
            .max()
            .unwrap_or(0);
        let returns =
            self.is_member(key.public(), &host) && !sync.all_vouches().any(|v| v.subject == host);
        let generation = (self.generation(&host) + u64::from(returns)).max(revoked + 1);
        self.vouch_for(key, host, generation);
        true
    }

    fn vouch_for(&mut self, key: &SecretKey, subject: EndpointId, generation: u64) {
        if let Some(mesh_id) = &self.mesh_id
            && subject != key.public()
        {
            let vouch = Vouch::new(key, mesh_id, subject, generation);
            self.add_vouch(key.public(), vouch);
        }
    }

    /// Returns false if this says nothing new.
    fn add_vouch(&mut self, me: EndpointId, vouch: Vouch) -> bool {
        if self.knows_vouch(&vouch) || vouch.generation <= self.revoked(&vouch.subject) {
            return false;
        }
        if vouch.subject == me {
            self.own_generation = self.own_generation.max(vouch.generation);
        }
        if let Some(peer) = self.peers.iter_mut().find(|p| p.id == vouch.subject) {
            peer.generation = peer.generation.max(vouch.generation);
        }
        self.vouches
            .retain(|v| (v.subject, v.voucher) != (vouch.subject, vouch.voucher));
        self.vouches.push(vouch);
        self.unsync();
        true
    }

    fn knows_vouch(&self, vouch: &Vouch) -> bool {
        self.vouches.iter().any(|v| {
            (v.subject, v.voucher) == (vouch.subject, vouch.voucher)
                && v.generation >= vouch.generation
        })
    }

    fn add_revocation(&mut self, revocation: Revocation) {
        let target = revocation.target;
        self.revocations
            .retain(|r| (r.target, r.by) != (target, revocation.by));
        self.revocations.push(revocation);
        let revoked = self.revoked(&target);
        // What it said about others no longer counts here, as nothing leads to
        // it. It stays for devices that were off and still go by it.
        self.vouches
            .retain(|v| v.subject != target || v.generation > revoked);
        self.unsync();
    }

    fn knows_revocation(&self, revocation: &Revocation) -> bool {
        self.revocations.iter().any(|r| {
            (r.target, r.by) == (revocation.target, revocation.by)
                && r.generation >= revocation.generation
        })
    }

    fn unsync(&mut self) {
        self.peers.iter_mut().for_each(|p| p.mesh_synced = false);
    }

    /// Signs the removal of `target` from the mesh. Its record stays for the
    /// caller to remove. False if it was never a member.
    pub fn revoke(&mut self, key: &SecretKey, target: EndpointId) -> bool {
        let me = key.public();
        let before = self.trusted(me, &[]);
        let Some(mesh_id) = self.mesh_id.clone() else {
            return false;
        };
        let Some(peer) = self.peers.iter().find(|p| p.id == target) else {
            return false;
        };
        if !before.contains(&target) {
            return false;
        }
        let generation = peer.generation.max(1);
        // Devices it introduced or removed stay that way, now on our word.
        let inherited: Vec<_> = self
            .revocations
            .iter()
            .filter(|r| r.by == target && r.target != me)
            .map(|r| Revocation::new(key, &mesh_id, r.target, r.generation))
            .collect();
        self.add_revocation(Revocation::new(key, &mesh_id, target, generation));
        for revocation in inherited {
            self.add_revocation(revocation);
        }
        let after = self.trusted(me, &[]);
        let orphans: Vec<_> = self
            .peers
            .iter()
            .filter(|p| p.id != target && before.contains(&p.id) && !after.contains(&p.id))
            .map(|p| (p.id, p.generation))
            .collect();
        for (id, generation) in orphans {
            self.vouch_for(key, id, generation);
        }
        true
    }

    /// What to tell the others before we leave the mesh. Any of them can pass
    /// it on.
    pub fn farewell(&self, key: &SecretKey) -> Option<MeshSync> {
        let mesh_id = self.mesh_id.clone()?;
        let mut revocations = self.revocations.clone();
        revocations.push(Revocation::new(
            key,
            &mesh_id,
            key.public(),
            self.own_generation,
        ));
        Some(MeshSync {
            mesh_id,
            vouches: self.vouches.clone(),
            revocations,
            ..Default::default()
        })
    }

    /// Forgets all peers and the mesh we shared with them.
    pub fn leave(&mut self) -> Vec<EndpointId> {
        let peers: Vec<_> = self.peers.iter().map(|p| p.id).collect();
        for id in &peers {
            self.forget(id);
        }
        self.mesh_id = None;
        self.own_generation = 1;
        self.vouches.clear();
        self.revocations.clear();
        peers
    }

    /// Merges the knowledge of another device. Nothing is taken on the word
    /// of whoever delivers it: each statement needs a signer we trust.
    pub fn apply(&mut self, key: &SecretKey, sync: &MeshSync) -> Applied {
        let mut out = Applied::default();
        if self.mesh_id.as_ref() != Some(&sync.mesh_id) {
            return out;
        }
        let me = key.public();
        let offered: Vec<_> = sync
            .all_vouches()
            .filter(|v| v.mesh_id == sync.mesh_id && !self.knows_vouch(v))
            .take(MAX_STATEMENTS)
            .filter(|v| v.verify())
            .cloned()
            .collect();
        let mut revocations: Vec<_> = sync
            .revocations
            .iter()
            .filter(|r| r.mesh_id == sync.mesh_id && !self.knows_revocation(r))
            .take(MAX_STATEMENTS)
            .filter(|r| r.verify())
            .cloned()
            .collect();

        // Each round may teach us a signer, or take one away.
        loop {
            let trusted = self.trusted(me, &offered);
            let (accepted, rest): (Vec<_>, Vec<_>) = revocations
                .into_iter()
                .partition(|r| trusted.contains(&r.by));
            if accepted.is_empty() {
                break;
            }
            revocations = rest;
            out.changed = true;
            let signers: Vec<_> = accepted
                .iter()
                .map(|r| {
                    let generation = self
                        .vouches
                        .iter()
                        .chain(&offered)
                        .filter(|v| v.subject == r.by && trusted.contains(&v.voucher))
                        .map(|v| v.generation)
                        .max();
                    (r.by, generation.unwrap_or(0))
                })
                .collect();
            for revocation in accepted {
                let target = revocation.target;
                // It left by itself. Whoever it introduced stays, now on our
                // word.
                let returned = self
                    .peers
                    .iter()
                    .any(|p| p.id == target && p.generation > revocation.generation);
                if revocation.by == target && target != me && !returned {
                    self.revoke(key, target);
                }
                self.add_revocation(revocation);
                let revoked = self.revoked(&target);
                if self
                    .peers
                    .iter()
                    .any(|p| p.id == target && p.generation <= revoked)
                {
                    self.forget(&target);
                    out.removed.push(target);
                }
            }
            // We may have known the signer only through the device it removed,
            // or be hearing of it for the first time.
            let trusted = self.trusted(me, &offered);
            for (id, generation) in signers {
                if !trusted.contains(&id) {
                    self.vouch_for(key, id, generation);
                }
            }
        }

        let trusted = self.trusted(me, &offered);
        for vouch in offered {
            if trusted.contains(&vouch.voucher) {
                out.changed |= self.add_vouch(me, vouch);
            }
        }

        let trusted = self.trusted(me, &[]);
        for member in &sync.members {
            if member.id != me
                && trusted.contains(&member.id)
                && !self.peers.iter().any(|p| p.id == member.id)
            {
                let mut record = self.record(member.id, member.device.clone());
                // It heard of us from someone else, if at all.
                record.informed = false;
                record.last_seen_ms = member.last_seen_ms;
                self.peers.push(record);
                self.unsync();
                out.added = true;
                out.changed = true;
            }
        }
        out
    }

    pub fn mesh_sync(&self, me: EndpointId) -> Option<MeshSync> {
        let mesh_id = self.mesh_id.clone()?;
        let trusted = self.trusted(me, &[]);
        let mut vouches = self.vouches.clone();
        let members = self
            .peers
            .iter()
            .filter(|p| trusted.contains(&p.id))
            .map(|p| MeshMember {
                id: p.id,
                device: p.device(),
                last_seen_ms: p.last_seen_ms,
                vouch: vouches
                    .iter()
                    .position(|v| v.subject == p.id)
                    .map(|i| vouches.swap_remove(i)),
            })
            .collect();
        Some(MeshSync {
            mesh_id,
            members,
            vouches,
            revocations: self.revocations.clone(),
        })
    }

    /// Whether `seen`, which passed between us and `peer`, holds everything
    /// we know.
    pub fn is_covered(&self, me: EndpointId, peer: &EndpointId, seen: &[&MeshSync]) -> bool {
        let trusted = self.trusted(me, &[]);
        self.vouches
            .iter()
            .all(|v| seen.iter().any(|s| s.all_vouches().any(|o| o == v)))
            && self
                .revocations
                .iter()
                .all(|r| seen.iter().any(|s| s.revocations.contains(r)))
            && self
                .peers
                .iter()
                .filter(|p| p.id != *peer && trusted.contains(&p.id))
                .all(|p| seen.iter().any(|s| s.members.iter().any(|m| m.id == p.id)))
    }

    /// A record for a device that just told us about itself.
    pub fn record(&self, id: EndpointId, device: DeviceInfo) -> PeerRecord {
        PeerRecord::new(id, device, self.generation(&id))
    }
}

fn is_mesh_id(id: &str) -> bool {
    HEXLOWER
        .decode(id.as_bytes())
        .is_ok_and(|bytes| bytes.len() == 32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::DeviceKind;

    struct Node {
        key: SecretKey,
        state: State,
    }

    impl Node {
        fn new() -> Self {
            Self {
                key: SecretKey::generate(),
                state: State::default(),
            }
        }

        fn id(&self) -> EndpointId {
            self.key.public()
        }

        fn info(&self) -> DeviceInfo {
            DeviceInfo {
                name: "Device".into(),
                kind: DeviceKind::Laptop,
                version: None,
                addr: self.id().into(),
                wake: None,
                receives: None,
                mark: None,
            }
        }

        fn sync(&self) -> MeshSync {
            self.state.mesh_sync(self.id()).unwrap()
        }

        fn hear(&mut self, other: &Node) -> Applied {
            self.state.apply(&self.key, &other.sync())
        }

        fn add(&mut self, other: &Node) {
            let record = self.state.record(other.id(), other.info());
            self.state.peers.retain(|p| p.id != other.id());
            self.state.peers.push(record);
        }

        fn unpair(&mut self, other: &Node) {
            assert!(self.state.revoke(&self.key, other.id()));
            self.state.forget(&other.id());
        }

        fn knows(&self, other: &Node) -> bool {
            self.state.peers.iter().any(|p| p.id == other.id())
                && self.state.is_member(self.id(), &other.id())
        }
    }

    /// The same steps as the engine takes over the network.
    fn pair(host: &mut Node, joiner: &mut Node) {
        let theirs = joiner.state.populated_mesh(joiner.id(), &host.id());
        let shared = host
            .state
            .vouch_for_joiner(&host.key, joiner.id(), theirs.as_deref());
        host.add(joiner);
        if shared {
            let sync = host.sync();
            assert!(joiner.state.vouch_for_host(&joiner.key, host.id(), &sync));
            joiner.add(host);
            joiner.state.apply(&joiner.key, &sync);
            host.hear(joiner);
        } else {
            joiner.add(host);
        }
    }

    #[test]
    fn everyone_learns_about_a_new_device() {
        let (mut a, mut b, mut c) = (Node::new(), Node::new(), Node::new());
        pair(&mut a, &mut b);
        pair(&mut a, &mut c);
        assert!(c.knows(&a) && c.knows(&b));
        assert!(b.hear(&a).added && b.knows(&c));
        assert!(!b.hear(&a).changed, "nothing new the second time");
        assert!(a.state.is_covered(a.id(), &b.id(), &[&b.sync()]));
    }

    #[test]
    fn a_new_device_can_show_the_code() {
        let (mut a, mut b, mut c) = (Node::new(), Node::new(), Node::new());
        pair(&mut a, &mut b);
        pair(&mut c, &mut a);
        assert_eq!(a.state.mesh_id, c.state.mesh_id);
        assert!(c.knows(&a) && c.knows(&b));
        assert!(b.hear(&a).added && b.knows(&c));
    }

    #[test]
    fn two_meshes_do_not_merge() {
        let (mut a, mut b) = (Node::new(), Node::new());
        let (mut x, mut y) = (Node::new(), Node::new());
        pair(&mut a, &mut b);
        pair(&mut x, &mut y);
        pair(&mut a, &mut x);
        assert_ne!(a.state.mesh_id, x.state.mesh_id);
        assert_eq!((a.state.peers.len(), x.state.peers.len()), (2, 2));
        assert!(!a.knows(&x) && !x.knows(&a));
        assert!(!b.hear(&x).changed && !b.hear(&a).added);
    }

    #[test]
    fn removing_the_introducer_keeps_the_others_together() {
        let (mut a, mut b, mut c) = (Node::new(), Node::new(), Node::new());
        pair(&mut a, &mut b);
        pair(&mut b, &mut c);
        a.hear(&b);
        assert!(a.knows(&c));
        a.unpair(&b);
        assert_eq!(c.hear(&a).removed, [b.id()]);
        assert!(a.knows(&c) && c.knows(&a));
        // Someone who only ever met C still gets to know A, and not B.
        let mut d = Node::new();
        pair(&mut c, &mut d);
        assert!(d.knows(&a) && !d.knows(&b));
        a.hear(&c);
        assert!(a.knows(&d));
    }

    #[test]
    fn a_device_that_was_off_still_meets_those_introduced_since() {
        // B only knows A, which brings in C and D and is then gone.
        for leaves in [true, false] {
            let (mut a, mut b) = (Node::new(), Node::new());
            let (mut c, mut d) = (Node::new(), Node::new());
            pair(&mut a, &mut b);
            pair(&mut a, &mut c);
            pair(&mut c, &mut d);
            if leaves {
                c.state.apply(&c.key, &a.state.farewell(&a.key).unwrap());
            } else {
                // C hears of it from D, which B never heard of.
                d.unpair(&a);
                c.hear(&d);
            }
            assert!(c.knows(&b) && !c.knows(&a), "{leaves}");
            // As when C introduces itself.
            let sync = c.sync().without_members();
            assert_eq!(b.state.apply(&b.key, &sync).removed, [a.id()]);
            assert!(b.state.is_member(b.id(), &c.id()), "{leaves}");
            b.add(&c);
            b.hear(&c);
            assert!(b.knows(&c) && b.knows(&d) && !b.knows(&a), "{leaves}");
        }
    }

    #[test]
    fn old_introductions_do_not_count_once_the_removal_is_known() {
        let (mut a, mut b, mut c) = (Node::new(), Node::new(), Node::new());
        pair(&mut a, &mut b);
        pair(&mut a, &mut c);
        b.hear(&a);
        b.unpair(&a);
        let mut accomplice = Node::new();
        pair(&mut a, &mut accomplice);
        // It may even sign a removal itself.
        accomplice.unpair(&a);
        b.hear(&accomplice);
        assert!(!b.state.is_member(b.id(), &accomplice.id()));
        assert!(b.knows(&c) && !b.knows(&a));
    }

    #[test]
    fn leaving_reaches_everyone_through_one_device() {
        let (mut a, mut b, mut c) = (Node::new(), Node::new(), Node::new());
        pair(&mut a, &mut b);
        pair(&mut b, &mut c);
        a.hear(&b);
        // B introduced the other two, and tells only one of them.
        let farewell = b.state.farewell(&b.key).unwrap();
        let heard = a.state.apply(&a.key, &farewell);
        assert_eq!(heard.removed, [b.id()]);
        assert_eq!(c.hear(&a).removed, [b.id()]);
        assert!(a.knows(&c) && c.knows(&a));

        assert_eq!(b.state.leave().len(), 2);
        assert!(b.state.peers.is_empty() && b.state.mesh_id.is_none());
        pair(&mut a, &mut b);
        c.hear(&a);
        assert!(c.knows(&b) && b.knows(&c));
        // An old farewell does not count against the new pairing.
        assert!(c.state.apply(&c.key, &farewell).removed.is_empty() && c.knows(&b));
    }

    #[test]
    fn an_old_farewell_does_not_undo_a_new_pairing() {
        for b_hosts in [false, true] {
            let (mut a, mut b, mut c) = (Node::new(), Node::new(), Node::new());
            pair(&mut a, &mut b);
            pair(&mut a, &mut c);
            b.hear(&a);
            // C is off when B leaves, and pairs with B before it hears of it.
            a.state.apply(&a.key, &b.state.farewell(&b.key).unwrap());
            b.state.leave();
            if b_hosts {
                pair(&mut b, &mut c);
            } else {
                pair(&mut c, &mut b);
            }
            assert!(c.hear(&a).removed.is_empty());
            a.hear(&c);
            b.hear(&c);
            for (one, other) in [(&a, &b), (&a, &c), (&b, &c)] {
                assert!(one.knows(other) && other.knows(one), "{b_hosts}");
            }
        }
    }

    #[test]
    fn a_removed_device_cannot_bring_in_others() {
        let (mut a, mut b, mut c) = (Node::new(), Node::new(), Node::new());
        pair(&mut a, &mut b);
        pair(&mut a, &mut c);
        b.hear(&a);
        a.unpair(&c);
        b.hear(&a);
        let mut accomplice = Node::new();
        pair(&mut c, &mut accomplice);
        for other in [&c, &accomplice] {
            assert!(!a.hear(other).changed && !b.hear(other).changed);
        }
        assert!(!a.knows(&accomplice) && !b.knows(&accomplice) && !b.knows(&c));
        // Nor can it take revenge.
        c.unpair(&b);
        assert!(!a.hear(&c).changed && a.knows(&b));
    }

    #[test]
    fn pairing_again_outranks_the_revocation() {
        let (mut a, mut b, mut c) = (Node::new(), Node::new(), Node::new());
        pair(&mut a, &mut b);
        pair(&mut a, &mut c);
        a.unpair(&c);
        b.hear(&a);
        pair(&mut a, &mut c);
        assert_eq!(c.state.own_generation, 2);
        b.hear(&a);
        assert!(b.knows(&c) && c.knows(&b));
        // A newcomer hears about both generations at once.
        let mut d = Node::new();
        pair(&mut c, &mut d);
        assert!(d.knows(&c) && d.knows(&a) && d.knows(&b));
    }

    #[test]
    fn altered_statements_fail() {
        let key = SecretKey::generate();
        let subject = SecretKey::generate().public();
        let vouch = Vouch::new(&key, "mesh", subject, 1);
        assert!(vouch.verify());
        for altered in [
            Vouch {
                generation: 2,
                ..vouch.clone()
            },
            Vouch {
                mesh_id: "other".into(),
                ..vouch.clone()
            },
            Vouch {
                sig: "AAAA".into(),
                ..vouch.clone()
            },
        ] {
            assert!(!altered.verify());
        }
        // One kind of statement cannot pass for the other.
        let revocation = Revocation {
            mesh_id: vouch.mesh_id,
            target: vouch.subject,
            generation: vouch.generation,
            by: vouch.voucher,
            sig: vouch.sig,
        };
        assert!(!revocation.verify());
    }
}
