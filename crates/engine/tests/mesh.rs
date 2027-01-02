//! Several real engines that share one mesh, talking over loopback.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use iroh::{
    Endpoint, EndpointAddr, SecretKey, TransportAddr,
    endpoint::{Connection, ConnectionError, presets},
};
use selo_engine::{
    ActionEvent, Battery, CallAlert, CallPhase, Clipboard, ClipboardImageEvent, Config, DataBody,
    DeviceKind, EndpointId, Engine, Event, Features, Media, MediaAction, MediaControl, Network,
    NotificationAction, NotificationButton, Phase, RemoteNotification, Transfer, WakePayload,
    content, decode_wake_payload, dispatch_inline, needs_sync, wake_is_ready_notice, wake_sender,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::{broadcast::Receiver, mpsc};

const PATIENCE: Duration = Duration::from_secs(20);
/// Long enough for something unwanted to arrive over loopback.
const QUIET: Duration = Duration::from_millis(700);

struct Device {
    engine: Engine,
    home: TempDir,
}

impl Device {
    async fn new(name: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        Self {
            engine: start(name, home.path()).await,
            home,
        }
    }

    fn id(&self) -> EndpointId {
        self.engine.id()
    }

    fn knows(&self, other: &Device) -> bool {
        self.engine.peers().iter().any(|p| p.id == other.id())
    }

    fn data(&self) -> std::path::PathBuf {
        self.home.path().join("data")
    }

    fn state(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.data().join("state.json")).unwrap()).unwrap()
    }

    fn key(&self) -> SecretKey {
        let bytes = std::fs::read(self.data().join("identity.key")).unwrap();
        SecretKey::from_bytes(&bytes.try_into().unwrap())
    }

    fn file(&self, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = self.home.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    async fn until_transfer(&self, check: impl Fn(&Transfer) -> bool) -> Arc<Transfer> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(t) = self.engine.transfers().into_iter().find(|t| check(t)) {
                return t;
            }
            assert!(
                Instant::now() < deadline,
                "have {:#?}",
                self.engine.transfers()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Delivers a file and a copied text straight to `other`.
    async fn reaches(&self, other: &Device, text: &str) {
        let path = self.file("hello.txt", text.as_bytes());
        let id = self.engine.send_paths(other.id(), &[path]).unwrap();
        self.until_transfer(|t| t.id == id && t.phase == Phase::Done)
            .await;
        let mut events = other.engine.events();
        self.engine
            .set_clipboard(text.into(), Some(vec![other.id()]), true)
            .unwrap();
        let got = until(&mut events, |e| match e {
            Event::Clipboard(c) => Some(c),
            _ => None,
        })
        .await;
        assert_eq!((got.peer, got.item.text.as_str()), (self.id(), text));
    }
}

fn laptop_content() -> Vec<String> {
    [
        "file",
        "text",
        "clipboard",
        "notification",
        "notification_dismiss",
        "call",
        "ringing",
    ]
    .map(Into::into)
    .into()
}

async fn start(name: &str, home: &Path) -> Engine {
    start_with(name, home, DeviceKind::Laptop, laptop_content()).await
}

async fn start_with(name: &str, home: &Path, kind: DeviceKind, receives: Vec<String>) -> Engine {
    start_marked(name, home, kind, receives, None).await
}

async fn start_marked(
    name: &str,
    home: &Path,
    kind: DeviceKind,
    receives: Vec<String>,
    mark: Option<&str>,
) -> Engine {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    Engine::start(Config {
        data_dir: home.join("data"),
        download_dir: home.join("in"),
        default_name: name.into(),
        kind,
        receives,
        mark: mark.map(Into::into),
        network: Network::Local,
        // Only phones have a mark, and they link through `watch_peers`.
        resident: mark.is_none(),
    })
    .await
    .unwrap()
}

async fn devices<const N: usize>(names: [&str; N]) -> [Device; N] {
    let mut out = Vec::new();
    for name in names {
        out.push(Device::new(name).await);
    }
    out.try_into().ok().unwrap()
}

async fn pair(host: &Device, joiner: &Device) {
    let link = host.engine.start_pairing().await.unwrap();
    joiner.engine.pair(&link).await.unwrap();
}

/// Three devices that all know each other.
async fn mesh() -> [Device; 3] {
    let all = devices(["Ana", "Ben", "Cleo"]).await;
    let [a, b, c] = &all;
    pair(a, b).await;
    pair(a, c).await;
    eventually("Ben and Cleo meet", || b.knows(c) && c.knows(b)).await;
    eventually("everyone is up to date", || {
        all.iter().all(|d| !needs_sync(&d.data()))
    })
    .await;
    all
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !check() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn until<T>(events: &mut Receiver<Event>, pick: impl Fn(Event) -> Option<T>) -> T {
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let Some(found) = pick(events.recv().await.unwrap()) {
                return found;
            }
        }
    })
    .await
    .expect("the event never came")
}

/// Fails if an event that `unwanted` recognises arrives, or already has.
async fn stays_quiet(events: &mut Receiver<Event>, unwanted: impl Fn(&Event) -> bool) {
    let end = tokio::time::Instant::now() + QUIET;
    while let Ok(event) = tokio::time::timeout_at(end, events.recv()).await {
        let event = event.unwrap();
        assert!(!unwanted(&event), "{event:?}");
    }
}

fn is_clipboard(event: &Event) -> bool {
    matches!(event, Event::Clipboard(_))
}

/// Dials with a device's own key, but says whatever the test wants.
struct Impostor(Endpoint);

impl Impostor {
    async fn new(key: SecretKey) -> Self {
        let endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(iroh::RelayMode::Disabled)
            .secret_key(key)
            .bind()
            .await
            .unwrap();
        Self(endpoint)
    }

    /// Returns the reply, or `None` if refused without one.
    async fn introduce(&self, to: &Device, mesh: Value) -> Option<Value> {
        let addr = address(to).await;
        let conn = self.0.connect(addr, b"selo-intro/2").await.unwrap();
        let device = json!({ "name": "Mallory", "kind": "phone", "addr": self.0.addr() });
        let msg = json!({ "type": "introduce", "device": device, "mesh": mesh });
        let reply = exchange(&conn, &msg).await;
        if reply.is_none() {
            assert!(was_refused(&conn), "{:?}", conn.close_reason());
        }
        reply
    }

    async fn can_link(&self, to: &Device) -> bool {
        let conn = self.0.connect(address(to).await, b"selo-link/2").await;
        let device = json!({ "name": "Mallory", "kind": "phone", "addr": self.0.addr() });
        exchange(
            &conn.unwrap(),
            &json!({ "type": "hello", "device": device }),
        )
        .await
        .is_some()
    }
}

/// Where a device listens, as told by its pairing link.
async fn address(device: &Device) -> EndpointAddr {
    let link = device.engine.start_pairing().await.unwrap();
    device.engine.stop_pairing();
    pairing_details(&link).0
}

fn pairing_details(link: &str) -> (EndpointAddr, [u8; 16]) {
    link_details(link, "selo://pair/")
}

fn link_details(link: &str, prefix: &str) -> (EndpointAddr, [u8; 16]) {
    let data = link.strip_prefix(prefix).unwrap();
    let bytes = data_encoding::BASE64URL_NOPAD
        .decode(data.as_bytes())
        .unwrap();
    let (version, addr, secret): (u8, EndpointAddr, [u8; 16]) =
        postcard::from_bytes(&bytes).unwrap();
    assert_eq!(version, 1);
    assert!(addr.addrs.iter().any(|a| matches!(a, TransportAddr::Ip(_))));
    (addr, secret)
}

async fn exchange(conn: &Connection, msg: &Value) -> Option<Value> {
    exchange_with_body(conn, msg, &[]).await
}

async fn exchange_with_body(conn: &Connection, msg: &Value, bytes: &[u8]) -> Option<Value> {
    let (mut send, mut recv) = conn.open_bi().await.ok()?;
    let body = serde_json::to_vec(msg).unwrap();
    send.write_all(&(body.len() as u32).to_be_bytes())
        .await
        .ok()?;
    send.write_all(&body).await.ok()?;
    send.write_all(bytes).await.ok()?;
    // Pairing keeps the stream open for mesh sync after the first reply.
    if conn.alpn() == b"selo-link/2" {
        send.finish().ok()?;
    }
    let mut len = [0; 4];
    recv.read_exact(&mut len).await.ok()?;
    let mut body = vec![0; u32::from_be_bytes(len) as usize];
    recv.read_exact(&mut body).await.ok()?;
    Some(serde_json::from_slice(&body).unwrap())
}

fn was_refused(conn: &Connection) -> bool {
    matches!(
        conn.close_reason(),
        Some(ConnectionError::ApplicationClosed(c)) if c.error_code == 1u32.into()
    )
}

/// Signs a vouch the way the protocol describes it.
fn vouch(key: &SecretKey, mesh_id: &str, subject: EndpointId, generation: u64) -> Value {
    let voucher = key.public();
    let mut signed = b"selo-vouch-v1\0".to_vec();
    signed.extend_from_slice(mesh_id.as_bytes());
    signed.push(0);
    signed.extend_from_slice(subject.as_bytes());
    signed.extend_from_slice(voucher.as_bytes());
    signed.extend_from_slice(&generation.to_be_bytes());
    json!({
        "mesh_id": mesh_id,
        "subject": subject,
        "voucher": voucher,
        "generation": generation,
        "sig": data_encoding::BASE64URL_NOPAD.encode(&key.sign(&signed).to_bytes()),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn mesh_auto_introduces_third_device() {
    let [a, b, c] = mesh().await;
    assert!(a.engine.mesh_id().is_some());
    assert_eq!(a.engine.mesh_id(), b.engine.mesh_id());
    assert_eq!(a.engine.mesh_id(), c.engine.mesh_id());
    assert_eq!(b.engine.peers().len(), 2);
    // Directly: the device that introduced them is gone.
    a.engine.shutdown().await;
    b.reaches(&c, "from Ben").await;
    c.reaches(&b, "from Cleo").await;
    assert_eq!(
        std::fs::read(c.home.path().join("in/hello.txt")).unwrap(),
        b"from Ben"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_device_can_show_its_code_to_the_mesh() {
    let [a, b, c] = devices(["Ana", "Ben", "Cleo"]).await;
    pair(&a, &b).await;
    pair(&c, &a).await;
    eventually("Ben and Cleo meet", || b.knows(&c) && c.knows(&b)).await;
    assert_eq!(b.engine.mesh_id(), c.engine.mesh_id());
    b.reaches(&c, "welcome").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mesh_introduces_even_when_voucher_is_offline() {
    introduced_by_absent_voucher(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mesh_introduces_even_when_voucher_has_left() {
    introduced_by_absent_voucher(true).await;
}

async fn introduced_by_absent_voucher(leaves: bool) {
    let [a, mut b, c] = devices(["Ana", "Ben", "Cleo"]).await;
    pair(&a, &b).await;
    // Restarting moves Ben to another port, so it returns only to those it
    // dials. That stands in for a device that comes back after Ana left.
    b.engine.shutdown().await;
    pair(&a, &c).await;
    if leaves {
        assert!(a.engine.leave(false).await.unwrap());
        assert!(!c.knows(&a));
    }
    a.engine.shutdown().await;
    assert!(c.knows(&b), "Cleo hears about Ben from Ana");
    b.engine = start("Ben", b.home.path()).await;
    assert!(!b.knows(&c), "nobody told Ben");

    // Cleo's copy of the address is stale, so it is brought up to date the
    // way discovery would.
    let mut state = c.state();
    c.engine.shutdown().await;
    let addr = address(&b).await;
    for peer in state["peers"].as_array_mut().unwrap() {
        if peer["id"] == json!(b.id()) {
            peer["addr"] = json!(addr);
        }
    }
    std::fs::write(c.data().join("state.json"), state.to_string()).unwrap();
    let c = Device {
        engine: start("Cleo", c.home.path()).await,
        home: c.home,
    };
    c.reaches(&b, "Ana sent me").await;
    assert!(b.knows(&c));
    assert_eq!(b.knows(&a), !leaves);
    b.reaches(&c, "come in").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mesh_revocation_propagates_and_blocks_reintro() {
    let [a, b, c] = mesh().await;
    b.reaches(&c, "hi").await;
    // Kept from before the removal, when it was valid.
    let old = c.state();
    let replay = json!({
        "mesh_id": old["mesh_id"],
        "vouches": old["vouches"],
    });
    let own = json!(c.id());
    assert!(
        old["vouches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["subject"] == own)
    );

    a.engine.unpair(c.id()).await;
    assert!(!a.knows(&c));
    eventually("Ben hears about it", || !b.knows(&c)).await;
    assert!(b.knows(&a) && a.knows(&b));

    // Cleo tries by itself, and learns that it is out.
    if c.knows(&b) {
        let _ = c.engine.send_text(b.id(), "still there?".into());
        eventually("Cleo gives up", || !c.knows(&b)).await;
    }
    let key = c.key();
    c.engine.shutdown().await;
    let impostor = Impostor::new(key).await;
    for device in [&a, &b] {
        let reply = impostor.introduce(device, replay.clone()).await.unwrap();
        assert_eq!(reply["type"], "mesh_sync", "{reply}");
        assert_eq!(reply["revocations"][0]["target"], own);
        assert_eq!(reply["members"], json!([]), "tells a stranger too much");
        assert!(!impostor.can_link(device).await);
        assert!(!device.knows(&c));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_reaches_devices_that_were_off() {
    let [a, b, c] = mesh().await;
    // Ana introduced the other two, and is the one to go.
    b.engine.shutdown().await;
    assert!(a.engine.leave(false).await.unwrap());
    assert!(a.engine.peers().is_empty());
    assert!(a.state()["mesh_id"].is_null());
    eventually("Cleo hears about it", || !c.knows(&a)).await;
    assert!(c.knows(&b));

    let back = start("Ben", b.home.path()).await;
    // As when its window opens.
    back.probe();
    let knows = |id| back.peers().iter().any(|p| p.id == id);
    eventually("Ben hears about it", || !knows(a.id())).await;
    assert!(knows(c.id()));
    let sent = back.send_text(c.id(), "just us".into()).unwrap();
    eventually("Ben still reaches Cleo", || {
        back.transfers()
            .iter()
            .any(|t| t.id == sent && t.phase == Phase::Done)
    })
    .await;

    pair(&c, &a).await;
    eventually("Ana is back", || {
        knows(a.id()) && a.engine.peers().len() == 2
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_alone_has_to_be_confirmed() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    b.engine.shutdown().await;
    let waiting = a.engine.send_text(b.id(), "later".into()).unwrap();
    assert!(!a.engine.leave(false).await.unwrap());
    assert!(a.knows(&b));
    assert!(a.engine.transfers()[0].phase != Phase::Cancelled);

    assert!(a.engine.leave(true).await.unwrap());
    assert!(!a.knows(&b));
    a.until_transfer(|t| t.id == waiting && t.phase == Phase::Cancelled)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_tells_devices_outside_the_mesh_only_once_it_does() {
    let [a, b, x, y] = devices(["Ana", "Ben", "Xaver", "Yara"]).await;
    pair(&a, &b).await;
    pair(&x, &y).await;
    pair(&a, &x).await;
    b.engine.shutdown().await;
    assert!(!a.engine.leave(false).await.unwrap());
    tokio::time::sleep(QUIET).await;
    assert!(a.knows(&x) && x.knows(&a));
    assert!(a.engine.leave(true).await.unwrap());
    eventually("Xaver hears about it", || !x.knows(&a)).await;
    assert!(x.knows(&y));
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_reports_that_it_could_not_be_saved() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    // In the way of the file that replaces the old state.
    std::fs::create_dir(a.data().join("state.tmp")).unwrap();
    assert!(a.engine.leave(true).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn revoked_device_can_rejoin_via_physical_qr_repair() {
    let [a, b, c] = mesh().await;
    a.engine.unpair(c.id()).await;
    eventually("Ben hears about it", || !b.knows(&c)).await;
    pair(&a, &c).await;
    assert_eq!(c.state()["own_generation"], 2);
    eventually("Ben accepts Cleo again", || b.knows(&c) && c.knows(&b)).await;
    c.reaches(&b, "back again").await;
    b.reaches(&c, "good").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn forged_or_foreign_vouch_is_rejected() {
    let [a, b, x, y] = devices(["Ana", "Ben", "Xaver", "Yara"]).await;
    pair(&a, &b).await;
    pair(&x, &y).await;
    let mesh_id = a.engine.mesh_id().unwrap();
    let foreign = x.engine.mesh_id().unwrap();
    assert_ne!(mesh_id, foreign);

    let mallory = SecretKey::generate();
    let me = mallory.public();
    let impostor = Impostor::new(mallory.clone()).await;
    // Ana's name under a signature by someone else.
    let mut forged = vouch(&mallory, &mesh_id, me, 1);
    forged["voucher"] = json!(a.id());
    // Signed by Ana, but altered since.
    let mut altered = vouch(&a.key(), &mesh_id, me, 1);
    altered["generation"] = json!(2);
    // Signed by Ana for someone else.
    let borrowed = vouch(&a.key(), &mesh_id, SecretKey::generate().public(), 1);
    // Fine by itself, from a device nobody here knows.
    let stranger = vouch(&x.key(), &mesh_id, me, 1);
    let own = vouch(&mallory, &mesh_id, me, 1);
    // Signed by Ana for another mesh.
    let elsewhere = vouch(&a.key(), &foreign, me, 1);
    let mut relabelled = elsewhere.clone();
    relabelled["mesh_id"] = json!(mesh_id);
    for bad in [
        forged, altered, borrowed, stranger, own, elsewhere, relabelled,
    ] {
        let mesh = json!({ "mesh_id": mesh_id, "vouches": [bad] });
        assert_eq!(impostor.introduce(&b, mesh).await, None);
        assert!(!impostor.can_link(&b).await);
    }
    let other = json!({ "mesh_id": foreign, "vouches": [vouch(&x.key(), &foreign, me, 1)] });
    assert_eq!(impostor.introduce(&b, other).await, None);
    assert_eq!(b.engine.peers().len(), 1);

    // The same steps with a real vouch do work, so the refusals mean something.
    let mesh = json!({ "mesh_id": mesh_id, "vouches": [vouch(&a.key(), &mesh_id, me, 1)] });
    let reply = impostor.introduce(&b, mesh).await.unwrap();
    assert_eq!(reply["type"], "paired");
    assert!(impostor.can_link(&b).await);
}

/// A phone with the app just installed and open: always with a new key.
async fn installed(name: &str, mark: &str) -> Device {
    let home = tempfile::tempdir().unwrap();
    let phone = DeviceKind::Phone;
    let engine = start_marked(name, home.path(), phone, laptop_content(), Some(mark)).await;
    let app = engine.clone();
    tokio::spawn(async move { app.watch_peers(false).await });
    Device { engine, home }
}

fn has_mark_of(device: &Device, phone: &Device) -> bool {
    let state = device.state();
    let mut peers = state["peers"].as_array().unwrap().iter();
    peers.any(|p| p["id"] == json!(phone.id()) && p["mark"].is_string())
}

fn old_entries(device: &Device) -> Vec<EndpointId> {
    let peers = device.engine.peers().into_iter();
    peers.filter(|p| p.same_hardware).map(|p| p.id).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reinstalled_phone_finds_and_removes_its_old_entry() {
    let [laptop, pc] = devices(["Laptop", "PC"]).await;
    let old = installed("Pixel 9", "this phone").await;
    let twin = installed("Pixel 9", "another phone").await;
    for other in [&old, &twin, &pc] {
        pair(&laptop, other).await;
    }
    eventually("the PC hears about both", || {
        has_mark_of(&pc, &old) && has_mark_of(&pc, &twin)
    })
    .await;
    old.engine.shutdown().await;

    // With a device that the old installation never paired with.
    let new = installed("Pixel 9", "this phone").await;
    pair(&pc, &new).await;
    assert_eq!(old_entries(&new), [old.id()]);
    let found = new.engine.peers().into_iter().find(|p| p.id == old.id());
    assert!(found.unwrap().last_seen_ms.is_some());
    eventually("all meet", || laptop.knows(&new) && twin.knows(&new)).await;
    for other in [&laptop, &pc, &twin] {
        assert!(other.knows(&old), "removed without asking");
        assert_eq!(old_entries(other), []);
    }

    new.engine.unpair(old.id()).await;
    assert_eq!(old_entries(&new), []);
    for other in [&laptop, &pc, &twin] {
        eventually("the old entry goes", || !other.knows(&old)).await;
        assert!(other.knows(&new) && new.knows(other));
    }
    new.reaches(&laptop, "still here").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reinstalled_phone_that_shows_the_code_finds_its_old_entry() {
    let laptop = Device::new("Laptop").await;
    let old = installed("Phone", "this phone").await;
    pair(&laptop, &old).await;
    eventually("it greets", || has_mark_of(&laptop, &old)).await;
    old.engine.shutdown().await;
    let new = installed("Phone", "this phone").await;
    pair(&new, &laptop).await;
    eventually("it hears about itself", || old_entries(&new) == [old.id()]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_old_entry_keeps_a_device_that_was_off() {
    let [mut laptop, pc] = devices(["Laptop", "PC"]).await;
    let old = installed("Phone", "this phone").await;
    pair(&old, &laptop).await;
    laptop.engine.shutdown().await;
    // Only the old installation ever introduces these two.
    pair(&old, &pc).await;
    eventually("it greets", || has_mark_of(&pc, &old)).await;
    old.engine.shutdown().await;

    let new = installed("Phone", "this phone").await;
    pair(&pc, &new).await;
    assert_eq!(old_entries(&new), [old.id()]);
    // Nobody answers the prompt during the first greeting.
    eventually("they link", || {
        new.engine.peers().iter().any(|p| p.connected)
    })
    .await;
    new.engine.unpair(old.id()).await;
    eventually("the PC removes it", || !pc.knows(&old)).await;
    new.engine.shutdown().await;
    pc.engine.shutdown().await;

    laptop.engine = start("Laptop", laptop.home.path()).await;
    assert!(!laptop.knows(&pc));
    // It listens somewhere else now. Discovery would tell the PC.
    let mut state = pc.state();
    let addr = json!(address(&laptop).await);
    for peer in state["peers"].as_array_mut().unwrap() {
        if peer["id"] == json!(laptop.id()) {
            peer["addr"] = addr.clone();
        }
    }
    std::fs::write(pc.data().join("state.json"), state.to_string()).unwrap();
    let pc = Device {
        engine: start("PC", pc.home.path()).await,
        home: pc.home,
    };
    pc.reaches(&laptop, "hello").await;
    eventually("the laptop hears it too", || !laptop.knows(&old)).await;
    assert!(laptop.knows(&pc) && pc.knows(&laptop));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_refuses_the_code_never_learns_the_mark() {
    let phone = installed("Phone", "this phone").await;
    let Impostor(host) = Impostor::new(SecretKey::generate()).await;
    host.set_alpns(vec![b"selo-pair/2".to_vec()]);
    let code = postcard::to_allocvec(&(1u8, host.addr(), [9u8; 16])).unwrap();
    let code = data_encoding::BASE64URL_NOPAD.encode(&code);
    let link = format!("selo://pair/{code}");
    let refuse = async {
        let conn = host.accept().await.unwrap().await.unwrap();
        let (_send, mut recv) = conn.accept_bi().await.unwrap();
        let mut len = [0; 4];
        recv.read_exact(&mut len).await.unwrap();
        let mut heard = vec![0; u32::from_be_bytes(len) as usize];
        recv.read_exact(&mut heard).await.unwrap();
        conn.close(0u32.into(), b"expired code");
        String::from_utf8(heard).unwrap()
    };
    let (result, heard) = tokio::join!(phone.engine.pair(&link), refuse);
    assert!(result.is_err());
    assert!(heard.contains("Phone"), "{heard}");
    assert!(!heard.contains("this phone"), "{heard}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_never_learns_the_mark() {
    let phone = installed("Phone", "this phone").await;
    let prefix = "selo://receive/";
    let Impostor(guest) = Impostor::new(SecretKey::generate()).await;
    let alpn = b"selo-once/1";
    guest.set_alpns(vec![alpn.to_vec()]);

    // The phone receives: everything it says until it hangs up.
    let (link, _) = phone.engine.start_receiving().await.unwrap();
    let (addr, secret) = link_details(&link, prefix);
    let conn = guest.connect(addr, alpn).await.unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let offer = br#"{"type":"offer","id":"a","text":"hello"}"#;
    send.write_all(&secret).await.unwrap();
    send.write_all(&(offer.len() as u32).to_be_bytes())
        .await
        .unwrap();
    send.write_all(offer).await.unwrap();
    send.finish().unwrap();
    let heard = recv.read_to_end(1 << 16).await.unwrap();
    let heard = String::from_utf8_lossy(&heard);
    assert!(heard.contains("done"), "{heard}");
    assert!(!heard.contains("this phone"), "{heard}");

    // The phone sends.
    let code = postcard::to_allocvec(&(1u8, guest.addr(), secret)).unwrap();
    let code = format!("{prefix}{}", data_encoding::BASE64URL_NOPAD.encode(&code));
    let text = Some("hello".into());
    phone.engine.send_once(&code, vec![], text).unwrap();
    let incoming = tokio::time::timeout(PATIENCE, guest.accept()).await;
    let conn = incoming.unwrap().unwrap().await.unwrap();
    let (mut send, mut recv) = conn.accept_bi().await.unwrap();
    recv.read_exact(&mut [0; 16]).await.unwrap();
    let ack = br#"{"type":"ack"}"#;
    send.write_all(&(ack.len() as u32).to_be_bytes())
        .await
        .unwrap();
    send.write_all(ack).await.unwrap();
    let mut len = [0; 4];
    recv.read_exact(&mut len).await.unwrap();
    let mut heard = vec![0; u32::from_be_bytes(len) as usize];
    recv.read_exact(&mut heard).await.unwrap();
    let heard = String::from_utf8(heard).unwrap();
    assert!(heard.contains("hello"), "{heard}");
    assert!(!heard.contains("this phone"), "{heard}");
}

#[tokio::test(flavor = "multi_thread")]
async fn meshes_of_different_people_stay_apart() {
    let [a, b, x, y] = devices(["Ana", "Ben", "Xaver", "Yara"]).await;
    pair(&a, &b).await;
    pair(&x, &y).await;
    pair(&a, &x).await;
    assert_ne!(a.engine.mesh_id(), x.engine.mesh_id());
    a.reaches(&x, "between us").await;
    tokio::time::sleep(QUIET).await;
    assert!(a.knows(&x) && x.knows(&a));
    assert!(!b.knows(&x) && !y.knows(&a) && !a.knows(&y));
}

#[tokio::test(flavor = "multi_thread")]
async fn clipboard_syncs_without_echo_loops_and_respects_toggle() {
    let [a, b, c] = mesh().await;
    let [mut at_a, mut at_b, mut at_c] = [&a, &b, &c].map(|d| d.engine.events());
    a.engine.set_clipboard("one".into(), None, false).unwrap();
    for (device, events) in [(&b, &mut at_b), (&c, &mut at_c)] {
        let got = until(events, |e| match e {
            Event::Clipboard(c) => Some(c),
            _ => None,
        })
        .await;
        assert_eq!((got.peer, got.peer_name.as_str()), (a.id(), "Ana"));
        assert_eq!(got.item.text, "one");
        assert_eq!(device.engine.latest_clipboard(), Some(got));
        // Its own clipboard watcher now reports the same text.
        device
            .engine
            .set_clipboard("one".into(), None, false)
            .unwrap();
    }
    for events in [&mut at_a, &mut at_b, &mut at_c] {
        stays_quiet(events, is_clipboard).await;
    }

    for ignored in [String::new(), "x".repeat(256 * 1024 + 1)] {
        a.engine.set_clipboard(ignored, None, true).unwrap();
    }
    assert_eq!(a.engine.latest_clipboard().unwrap().item.text, "one");

    let off = Features {
        clipboard: false,
        ..Features::default()
    };
    b.engine.set_features(off);
    assert_eq!(b.engine.features(), off);
    until(&mut at_b, |e| {
        matches!(e, Event::FeaturesChanged(f) if f == off).then_some(())
    })
    .await;
    // Neither receives nor shares.
    c.engine.set_clipboard("two".into(), None, false).unwrap();
    let got = until(&mut at_a, |e| match e {
        Event::Clipboard(c) => Some(c.item.text),
        _ => None,
    });
    assert_eq!(got.await, "two");
    b.engine.set_clipboard("three".into(), None, false).unwrap();
    for events in [&mut at_a, &mut at_b, &mut at_c] {
        stays_quiet(events, is_clipboard).await;
    }
    // Unless the user asks for it.
    b.engine.set_clipboard("four".into(), None, true).unwrap();
    let got = until(&mut at_c, |e| match e {
        Event::Clipboard(c) => Some(c.item.text),
        _ => None,
    });
    assert_eq!(got.await, "four");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_returning_device_catches_up_on_the_clipboard() {
    let [a, mut b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    b.engine.shutdown().await;
    a.engine
        .set_clipboard("while you were out".into(), None, false)
        .unwrap();
    b.engine = start("Ben", b.home.path()).await;
    assert_eq!(b.engine.latest_clipboard(), None);
    b.engine.probe();
    eventually("Ben catches up", || {
        b.engine
            .latest_clipboard()
            .is_some_and(|c| c.item.text == "while you were out" && c.peer == a.id())
    })
    .await;
}

fn message(id: &str, text: &str) -> RemoteNotification {
    RemoteNotification {
        id: id.into(),
        dismiss_id: None,
        app_id: "org.example.chat".into(),
        app: "Chat".into(),
        title: "Dana".into(),
        text: text.into(),
        timestamp_ms: 1,
        buttons: Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn notifications_mirror_and_dismiss_both_ways() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    for (from, to) in [(&a, &b), (&b, &a)] {
        let (mut at_from, mut at_to) = (from.engine.events(), to.engine.events());
        from.engine
            .push_notification(message("n1", &"é".repeat(5000)));
        let got = until(&mut at_to, |e| match e {
            Event::Notification(n) => Some(n),
            _ => None,
        })
        .await;
        assert_eq!((got.peer, got.notification.id.as_str()), (from.id(), "n1"));
        assert_eq!(got.notification.text, "é".repeat(1000));
        to.engine.dismiss_notification(got.peer, "n1".into());
        let dismissed = until(&mut at_from, |e| match e {
            Event::NotificationDismissed { peer, id } => Some((peer, id)),
            _ => None,
        });
        assert_eq!(dismissed.await, (to.id(), "n1".to_owned()));
    }

    b.engine.set_features(Features {
        notifications: false,
        ..Features::default()
    });
    let mut at_b = b.engine.events();
    a.engine.push_notification(message("n2", "hello"));
    stays_quiet(&mut at_b, |e| matches!(e, Event::Notification(_))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clearing_one_call_alert_leaves_other_peers_alone() {
    let [a, b, c] = devices(["Ana", "Ben", "Cam"]).await;
    pair(&a, &b).await;
    pair(&a, &c).await;
    let mut ben = b.engine.events();
    let mut cam = c.engine.events();
    a.engine.end_call_on(b.id(), "call".into());
    let alert = until(&mut ben, |event| match event {
        Event::Call(c) => Some(c.call),
        _ => None,
    })
    .await;
    assert_eq!(alert.id, "call");
    assert_eq!(alert.phase, CallPhase::Ended);
    stays_quiet(&mut cam, |e| matches!(e, Event::Call(_))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn call_alerts_ring_and_end() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    let mut events = b.engine.events();
    let call = |phase| CallAlert {
        id: "call-1".into(),
        caller: "Dana".into(),
        app: "Phone".into(),
        phase,
        timestamp_ms: 1,
    };
    for phase in [CallPhase::Ringing, CallPhase::Ended] {
        a.engine.push_call(call(phase));
        let got = until(&mut events, |e| match e {
            Event::Call(c) => Some(c),
            _ => None,
        })
        .await;
        assert_eq!((got.peer, got.peer_name.as_str()), (a.id(), "Ana"));
        assert_eq!(got.call, call(phase));
    }
    // Late news of a call that is over.
    a.engine.push_call(call(CallPhase::Ringing));
    stays_quiet(&mut events, |e| matches!(e, Event::Call(_))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn inline_wake_payload_round_trip_and_topic_isolation() {
    let [a, b, stranger] = devices(["Ana", "Ben", "Mallory"]).await;
    pair(&a, &b).await;
    let from_name = || "Ana".to_owned();
    let payloads = [
        WakePayload::Clipboard {
            from_name: from_name(),
            item: Clipboard {
                id: "c1".into(),
                text: "copied".into(),
                timestamp_ms: 1,
                origin: a.id(),
            },
        },
        WakePayload::Notification {
            from_name: from_name(),
            notification: message("n1", "hello"),
        },
        WakePayload::NotificationDismiss { id: "n2".into() },
        WakePayload::Call {
            from_name: from_name(),
            call: CallAlert {
                id: "call-1".into(),
                caller: "Dana".into(),
                app: "Phone".into(),
                phase: CallPhase::Ringing,
                timestamp_ms: 1,
            },
        },
    ];
    let topics = payloads.each_ref().map(WakePayload::topic);
    assert_eq!(
        topics,
        ["selo-clip", "selo-note", "selo-dismiss", "selo-call"]
    );

    let body = |from: &Device, payload: &WakePayload| {
        json!({ "from": { "id": from.id(), "addrs": [] }, "ready": true, "payload": payload })
            .to_string()
            .into_bytes()
    };
    let mut events = b.engine.events();
    for payload in &payloads {
        let wire = json!(payload);
        assert_eq!(wire["capability"], payload.capability());
        assert!(wire.get("body").is_some());
        let bytes = body(&a, payload);
        assert_eq!(decode_wake_payload(&bytes).as_ref(), Some(payload));
        assert_eq!(wake_sender(&bytes), Some(a.id()));
        assert!(!wake_is_ready_notice(&bytes));
        assert!(b.engine.handle_wake(&body(&stranger, payload)).is_err());
        let paired = |peer| peer == a.id();
        let disabled = Features {
            clipboard: false,
            notifications: false,
            calls: false,
            media: false,
        };
        assert!(dispatch_inline(
            &body(&stranger, payload),
            &laptop_content(),
            Features::default(),
            paired,
            |_| panic!("unpaired sender")
        ));
        let mut delivered = false;
        assert!(dispatch_inline(
            &bytes,
            &laptop_content(),
            disabled,
            paired,
            |_| { delivered = true }
        ));
        // Dismissals still clear old alerts after sync is disabled.
        assert_eq!(
            delivered,
            matches!(payload, WakePayload::NotificationDismiss { .. })
        );

        let mut inline = None;
        assert!(dispatch_inline(
            &bytes,
            &laptop_content(),
            Features::default(),
            paired,
            |event| inline = Some(event)
        ));
        let inline = inline.expect("missing inline event");
        b.engine.handle_wake(&bytes).unwrap();
        until(&mut events, |event| {
            let same = match (&event, &inline) {
                (Event::Clipboard(a), Event::Clipboard(b)) => a == b,
                (Event::Notification(a), Event::Notification(b)) => a == b,
                (
                    Event::NotificationDismissed { peer: a, id: x },
                    Event::NotificationDismissed { peer: b, id: y },
                ) => a == b && x == y,
                (Event::Call(a), Event::Call(b)) => a == b,
                _ => false,
            };
            same.then_some(())
        })
        .await;
    }

    // Future capabilities and new values in a known schema are consumed silently.
    let from = json!({ "id": a.id(), "addrs": [] });
    for payload in [
        json!({"capability": "media", "body": "Song"}),
        json!({"capability": "call", "body": {"phase": "on_hold"}}),
    ] {
        let push = json!({"from": from, "ready": true, "payload": payload}).to_string();
        let bytes = push.as_bytes();
        assert_eq!(decode_wake_payload(bytes), Some(WakePayload::Unknown));
        assert!(!wake_is_ready_notice(bytes));
        assert!(dispatch_inline(
            bytes,
            &laptop_content(),
            Features::default(),
            |_| true,
            |_| panic!("unrecognised inline event")
        ));
    }

    let plain = json!({ "from": from, "ready": true }).to_string();
    assert!(wake_is_ready_notice(plain.as_bytes()));
    assert!(!dispatch_inline(
        plain.as_bytes(),
        &laptop_content(),
        Features::default(),
        |_| true,
        |_| panic!("no payload")
    ));
    assert_eq!(decode_wake_payload(plain.as_bytes()), None);
    assert_eq!(decode_wake_payload(b"nonsense"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn send_to_multiple_devices_delivers_to_all() {
    let [a, b, c] = mesh().await;
    let both = [b.id(), c.id()];
    let path = a.file("photo.jpg", &[7; 100_000]);
    let ids = a.engine.send_paths_many(&both, &[path]).unwrap();
    assert_eq!(ids.len(), 2);
    let texts = a.engine.send_text_many(&both, "hello".into()).unwrap();
    for id in ids.iter().chain(&texts) {
        a.until_transfer(|t| t.id == *id && t.phase == Phase::Done)
            .await;
    }
    for device in [&b, &c] {
        let photo = device.home.path().join("in/photo.jpg");
        assert_eq!(std::fs::read(photo).unwrap(), [7; 100_000]);
        device
            .until_transfer(|t| t.text.as_deref() == Some("hello") && t.phase == Phase::Done)
            .await;
    }
    // One wrong device, and nothing is sent at all.
    let before = a.engine.transfers().len();
    let mixed = [b.id(), SecretKey::generate().public()];
    assert!(a.engine.send_text_many(&mixed, "no".into()).is_err());
    assert_eq!(a.engine.transfers().len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn state_from_an_older_version_still_loads() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    a.engine.shutdown().await;
    let mut state = a.state();
    let new = [
        "mesh_id",
        "own_generation",
        "vouches",
        "revocations",
        "features",
    ];
    for field in new {
        state.as_object_mut().unwrap().remove(field);
    }
    let peer = state["peers"][0].as_object_mut().unwrap();
    peer.remove("generation");
    peer.remove("mesh_synced");
    std::fs::write(a.data().join("state.json"), state.to_string()).unwrap();
    assert!(!needs_sync(&a.data()), "an old pairing owes nobody news");
    let a = Device {
        engine: start("Ana", a.home.path()).await,
        home: a.home,
    };
    assert!(a.knows(&b));
    assert_eq!(a.engine.features(), Features::default());
    a.reaches(&b, "still paired").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn per_device_sharing_filters_continuity_targets() {
    let [phone, laptop, server] = mesh().await;
    let mut laptop_events = laptop.engine.events();
    let mut server_events = server.engine.events();

    phone
        .engine
        .set_peer_features(
            server.id(),
            Features {
                clipboard: false,
                notifications: false,
                calls: false,
                media: true,
            },
        )
        .unwrap();
    assert_eq!(
        phone.engine.peer_features(server.id()).unwrap(),
        Features {
            clipboard: false,
            notifications: false,
            calls: false,
            media: true,
        }
    );

    phone
        .engine
        .set_clipboard("secret".into(), None, false)
        .unwrap();
    phone.engine.push_notification(RemoteNotification {
        id: "n1".into(),
        dismiss_id: None,
        app_id: "org.example.chat".into(),
        app: "Chat".into(),
        title: "Dana".into(),
        text: "Hi".into(),
        timestamp_ms: 1,
        buttons: Vec::new(),
    });
    phone.engine.push_call(CallAlert {
        id: "c1".into(),
        caller: "Dana".into(),
        app: "Phone".into(),
        phase: CallPhase::Ringing,
        timestamp_ms: 1,
    });

    // All three are fanned out concurrently and may arrive in any order.
    let (mut got_clip, mut got_note, mut got_call) = (false, false, false);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(got_clip && got_note && got_call) {
            match laptop_events.recv().await.unwrap() {
                Event::Clipboard(c) if c.item.text == "secret" => got_clip = true,
                Event::Notification(n) if n.notification.id == "n1" => got_note = true,
                Event::Call(c) if c.call.id == "c1" => got_call = true,
                _ => {}
            }
        }
    })
    .await
    .expect("expected clipboard, notification, and call events on laptop");

    let leaked = tokio::time::timeout(Duration::from_millis(400), async {
        loop {
            match server_events.recv().await {
                Ok(Event::Clipboard(_) | Event::Notification(_) | Event::Call(_)) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    })
    .await;
    assert_ne!(
        leaked,
        Ok(true),
        "server should not receive disabled events"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn receiver_feature_advertisement_stops_sender() {
    let [phone, server] = devices(["Phone", "Server"]).await;
    pair(&phone, &server).await;

    // Ensure a live connection exists so set_features propagates via Hello.
    phone.reaches(&server, "warm").await;
    server.engine.set_features(Features {
        clipboard: true,
        notifications: false,
        calls: false,
        media: true,
    });
    // Wait briefly for the greeting to arrive on phone.
    tokio::time::sleep(Duration::from_millis(300)).await;

    let mut server_events = server.engine.events();
    phone.engine.push_notification(RemoteNotification {
        id: "n2".into(),
        dismiss_id: None,
        app_id: "org.example.chat".into(),
        app: "Chat".into(),
        title: "Dana".into(),
        text: "No".into(),
        timestamp_ms: 2,
        buttons: Vec::new(),
    });
    phone.engine.push_call(CallAlert {
        id: "c2".into(),
        caller: "Dana".into(),
        app: "Phone".into(),
        phase: CallPhase::Ringing,
        timestamp_ms: 2,
    });
    phone
        .engine
        .set_clipboard("yes".into(), None, false)
        .unwrap();

    until(&mut server_events, |e| {
        matches!(e, Event::Clipboard(c) if c.item.text == "yes").then_some(())
    })
    .await;
    let leaked = tokio::time::timeout(Duration::from_millis(400), async {
        loop {
            match server_events.recv().await {
                Ok(Event::Notification(_) | Event::Call(_)) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    })
    .await;
    assert_ne!(
        leaked,
        Ok(true),
        "server advertised no calls or notifications"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_only_gets_what_it_has_a_use_for() {
    let phone = Device::new("Phone").await;
    let home = tempfile::tempdir().unwrap();
    let mut list = laptop_content();
    list.retain(|name| name != content::NOTIFICATION && name != content::CALL);
    let engine = start_with("Server", home.path(), DeviceKind::Laptop, list).await;
    let server = Device { engine, home };
    pair(&phone, &server).await;
    let takes = |name: &str| phone.engine.peers()[0].receives.contains(name);
    assert!(takes(content::FILE) && takes(content::CLIPBOARD));
    assert!(!takes(content::NOTIFICATION) && !takes(content::CALL));

    let mut events = server.engine.events();
    phone.engine.push_notification(message("n1", "Hi"));
    phone.reaches(&server, "still useful").await;
    stays_quiet(&mut events, |e| matches!(e, Event::Notification(_))).await;

    // Someone started a desktop on it, and named a thing of their own.
    assert!(
        server
            .engine
            .set_receivable(&[content::NOTIFICATION, "Not a name"], true)
            .is_err()
    );
    let more = [content::NOTIFICATION, "org.example.todo"];
    server.engine.set_receivable(&more, true).unwrap();
    eventually("the phone hears about it", || {
        takes(content::NOTIFICATION) && takes("org.example.todo")
    })
    .await;
    assert!(!takes("Not a name"));
    phone.engine.push_notification(message("n2", "Hi"));
    until(&mut events, |e| {
        matches!(e, Event::Notification(n) if n.notification.id == "n2").then_some(())
    })
    .await;
}

/// Answer one request without relying on the engine's frame definitions.
async fn answer(conn: &Connection, response: &Value) -> Value {
    let (mut send, mut recv) = tokio::time::timeout(PATIENCE, conn.accept_bi())
        .await
        .unwrap()
        .unwrap();
    let frame = recv.read_to_end(8192).await.unwrap();
    let n = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
    let (header, bytes) = frame[4..].split_at(n);
    let request: Value = serde_json::from_slice(header).unwrap();
    assert_eq!(request["size"].as_u64().unwrap_or(0), bytes.len() as u64);
    let body = serde_json::to_vec(response).unwrap();
    send.write_all(&(body.len() as u32).to_be_bytes())
        .await
        .unwrap();
    send.write_all(&body).await.unwrap();
    send.finish().unwrap();
    request
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_a_link_to_deliver_a_copy_sends_it_only_once() {
    let laptop = Device::new("Laptop").await;
    let Impostor(reader) = Impostor::new(SecretKey::generate()).await;
    reader.set_alpns(vec![b"selo-link/2".to_vec()]);
    let device = json!({
        "name": "Reader", "kind": "tablet", "addr": reader.addr(),
        "receives": { "clipboard": {} }
    });
    let (addr, secret) = pairing_details(&laptop.engine.start_pairing().await.unwrap());
    let pair = reader.connect(addr, b"selo-pair/2").await.unwrap();
    let request = json!({
        "type": "pair", "secret": data_encoding::HEXLOWER.encode(&secret), "device": device
    });
    assert_eq!(exchange(&pair, &request).await.unwrap()["type"], "paired");
    pair.close(0u32.into(), b"paired");
    laptop
        .engine
        .set_clipboard("first copy".into(), Some(vec![reader.id()]), true)
        .unwrap();

    let incoming = tokio::time::timeout(PATIENCE, reader.accept())
        .await
        .unwrap()
        .unwrap();
    let conn = incoming.await.unwrap();
    let hello = json!({ "type": "hello", "device": device });
    assert_eq!(answer(&conn, &hello).await["type"], "hello");
    let copy = answer(&conn, &json!({"type": "ack"})).await;
    assert_eq!(copy["capability"], "clipboard");
    assert!(copy.get("replay").is_none());
    assert!(tokio::time::timeout(QUIET, conn.accept_bi()).await.is_err());
    laptop.engine.shutdown().await;
    reader.close().await;
}

/// This reader has no Selo handlers or knowledge of the other schemas.
#[tokio::test]
async fn a_reader_exchanges_opaque_bytes_on_the_same_link_as_text() {
    const PROGRESS: &str = "org.example.reader.progress.v1";
    let laptop = Device::new("Laptop").await;
    laptop.engine.set_receivable(&[PROGRESS], true).unwrap();

    // Speak the wire protocol independently of the engine's message types.
    let Impostor(reader) = Impostor::new(SecretKey::generate()).await;
    let device = json!({
        "name": "Reader", "kind": "reader", "addr": reader.addr(),
        "receives": { (PROGRESS): {} }
    });
    let (addr, secret) = pairing_details(&laptop.engine.start_pairing().await.unwrap());
    let pair = reader.connect(addr.clone(), b"selo-pair/2").await.unwrap();
    let request = json!({
        "type": "pair", "secret": data_encoding::HEXLOWER.encode(&secret), "device": device
    });
    let paired = exchange(&pair, &request).await.unwrap();
    assert_eq!(paired["type"], "paired");
    pair.close(0u32.into(), b"paired");
    assert_eq!(laptop.engine.peers()[0].receives, [PROGRESS.into()].into());
    assert!(laptop.engine.send_text(reader.id(), "hi".into()).is_err());

    let conn = reader.connect(addr, b"selo-link/2").await.unwrap();
    let hello = json!({ "type": "hello", "device": device });
    let reply = exchange(&conn, &hello).await.unwrap();
    assert_eq!(reply["device"]["receives"][PROGRESS], json!({}));

    // A name already advertised needs no refresh, probe or extra stream.
    laptop.engine.set_receivable(&[PROGRESS], true).unwrap();
    laptop.engine.set_features(laptop.engine.features());
    let unused: Vec<_> = (0..64).map(|i| format!("test.{i}")).collect();
    let extra: Vec<_> = unused.iter().map(String::as_str).collect();
    assert!(laptop.engine.set_receivable(&extra, true).is_err());
    assert!(tokio::time::timeout(QUIET, conn.accept_bi()).await.is_err());

    let message =
        json!({"type":"data","capability":PROGRESS,"id":"page-3","size":3,"metadata":{"book":12}});
    for bad in [
        json!({"capability":"org.example.reader.progress.v2"}),
        json!({"capability":"file"}),
        json!({"size":-1}),
        json!({"id":"../page"}),
        json!({"size":"large"}),
        json!({"type":"extension"}),
    ] {
        let mut request = message.clone();
        request
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let reply = exchange(&conn, &request).await.unwrap();
        assert_eq!(reply["type"], "reject");
        assert_eq!(reply["code"], "not_taken");
    }
    assert!(laptop.engine.pending_data().is_empty());
    for _ in 0..2 {
        assert_eq!(
            exchange_with_body(&conn, &message, &[0, 255, 16])
                .await
                .unwrap()["type"],
            "ack"
        );
    }
    assert_eq!(
        exchange_with_body(&conn, &message, &[0, 255, 17])
            .await
            .unwrap()["code"],
        "not_taken"
    );
    let items = laptop.engine.pending_data();
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.peer, reader.id());
    assert_eq!(item.capability, PROGRESS);
    assert_eq!(item.id, "page-3");
    assert_eq!(item.metadata, json!({"book":12}));
    assert_eq!(item.payload, DataBody::Bytes([0, 255, 16].to_vec()));
    laptop
        .engine
        .acknowledge_data(reader.id(), PROGRESS, &item.id)
        .unwrap();
    assert_eq!(
        exchange_with_body(&conn, &message, &[0, 255, 16])
            .await
            .unwrap()["type"],
        "ack"
    );
    assert_eq!(
        exchange_with_body(&conn, &message, &[0, 255, 17])
            .await
            .unwrap()["code"],
        "not_taken"
    );
    assert!(laptop.engine.pending_data().is_empty());
    assert!(laptop.engine.transfers().is_empty());

    // A reader can send its own metadata before the first byte of a stream.
    let header = json!({"type":"data","capability":PROGRESS,"id":"notes","size":3,
        "resume":true,"metadata":{"title":"Notes"}});
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let bytes = serde_json::to_vec(&header).unwrap();
    send.write_all(&(bytes.len() as u32).to_be_bytes())
        .await
        .unwrap();
    send.write_all(&bytes).await.unwrap();
    let reply = async |recv: &mut iroh::endpoint::RecvStream| {
        let mut len = [0; 4];
        recv.read_exact(&mut len).await.unwrap();
        let mut body = vec![0; u32::from_be_bytes(len) as usize];
        recv.read_exact(&mut body).await.unwrap();
        serde_json::from_slice::<Value>(&body).unwrap()
    };
    assert_eq!(
        reply(&mut recv).await,
        json!({"type":"accept","offsets":[0]})
    );
    send.write_all(b"abc").await.unwrap();
    send.finish().unwrap();
    assert_eq!(reply(&mut recv).await["type"], "done");
    let item = laptop.engine.next_data().await.unwrap();
    assert_eq!(item.metadata, header["metadata"]);
    let DataBody::File(path) = item.payload else {
        panic!("expected stream");
    };
    assert_eq!(std::fs::read(path).unwrap(), b"abc");
    laptop
        .engine
        .acknowledge_data(reader.id(), PROGRESS, "notes")
        .unwrap();

    // A refusal only affects that stream. The same envelope carries text.
    let text = json!({
        "type":"data", "capability":"text", "id":"note",
        "size":13
    });
    assert_eq!(
        exchange_with_body(&conn, &text, b"Chapter three")
            .await
            .unwrap()["type"],
        "done"
    );
    assert_eq!(
        laptop
            .engine
            .transfers()
            .into_iter()
            .find_map(|t| t.text.clone())
            .as_deref(),
        Some("Chapter three")
    );
    // A real list change needs just one greeting on the existing connection.
    // It should not also exchange mesh records or replay unrelated content.
    laptop
        .engine
        .set_receivable(&["progress.v2", "bookmarks"], true)
        .unwrap();
    let update = answer(&conn, &hello).await;
    assert_eq!(update["type"], "hello");
    assert!(update.get("mesh").is_none());
    for name in ["progress.v2", "bookmarks"] {
        assert_eq!(update["device"]["receives"][name], json!({}));
    }
    assert!(tokio::time::timeout(QUIET, conn.accept_bi()).await.is_err());
    laptop.engine.shutdown().await;
    reader.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_can_be_the_only_handler_and_survive_restarts() {
    const NAME: &str = "progress";
    let mut sender = Device::new("Laptop").await;
    let home = tempfile::tempdir().unwrap();
    let reader = || start_with("Reader", home.path(), DeviceKind::Tablet, vec![NAME.into()]);
    let first = reader().await;
    let id = first.id();
    let send = sender.id();
    let link = first.start_pairing().await.unwrap();
    let peer = sender.engine.pair(&link).await.unwrap();
    assert_eq!(peer.receives, [NAME.to_owned()].into());
    assert!(sender.engine.send_text(id, "no".into()).is_err());
    assert!(sender.engine.transfers().is_empty());
    first.shutdown().await;
    let body = b"\x00\xffreader";
    let job = sender.engine.send_data(id, NAME, body).unwrap();
    sender.engine.shutdown().await;
    sender.engine = start("Laptop", sender.home.path()).await;
    assert_eq!(sender.engine.transfers()[0].id, job);
    let second = reader().await;
    // Refresh local addresses after restarting both endpoints on new ports.
    sender
        .engine
        .pair(&second.start_pairing().await.unwrap())
        .await
        .unwrap();
    let item = tokio::time::timeout(PATIENCE, second.next_data())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(item.peer, send);
    assert_eq!(item.capability, NAME);
    assert_eq!(item.id, job);
    assert_eq!(item.payload, DataBody::Bytes(body.to_vec()));
    sender
        .until_transfer(|t| t.id == job && t.phase == Phase::Done)
        .await;
    second.shutdown().await;
    let third = reader().await;
    assert!(third.pending_data() == [item]);
    third.acknowledge_data(send, NAME, &job).unwrap();
    third.shutdown().await;
    let last = reader().await;
    assert!(last.pending_data().is_empty());
    last.shutdown().await;
    assert!(last.next_data().await.is_none());
    sender.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_client_can_choose_the_same_inbox_for_text_battery_and_its_own_name() {
    let a = Device::new("Laptop").await;
    let home = tempfile::tempdir().unwrap();
    let names = ["text", "battery", "org.example.reader.v1"].map(String::from);
    let b = Engine::start_with_inbox(
        Config {
            data_dir: home.path().join("data"),
            download_dir: home.path().join("in"),
            default_name: "Reader".into(),
            kind: DeviceKind::Tablet,
            receives: names.to_vec(),
            mark: None,
            network: Network::Local,
            resident: false,
        },
        &names,
    )
    .await
    .unwrap();
    a.engine
        .pair(&b.start_pairing().await.unwrap())
        .await
        .unwrap();
    let job = a.engine.send_text(b.id(), "hello".into()).unwrap();
    a.until_transfer(|t| t.id == job && t.phase == Phase::Done)
        .await;
    a.engine.set_battery(battery(55, false));
    eventually("battery", || b.pending_data().len() == 2).await;
    a.engine
        .send_live(b.id(), &names[2], &[0, 255])
        .await
        .unwrap();
    assert!(
        a.engine
            .send_data(b.id(), "org.example.reader.v2", b"")
            .is_err()
    );
    let items = b.pending_data();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].payload, DataBody::Bytes(b"hello".to_vec()));
    assert_eq!(items[1].capability, "battery");
    let DataBody::Bytes(bytes) = &items[1].payload else {
        panic!("expected inline battery")
    };
    assert_eq!(
        serde_json::from_slice::<Value>(bytes).unwrap()["percent"],
        55
    );
    assert_eq!(items[2].payload, DataBody::Bytes([0, 255].to_vec()));
    assert!(b.peers()[0].battery.is_none());
    assert!(b.transfers().is_empty());
    b.set_receivable(&[&names[2]], false).unwrap();
    eventually("withdrawn", || {
        !a.engine.peers()[0].receives.contains(&names[2])
    })
    .await;
    assert!(a.engine.send_live(b.id(), &names[2], b"new").await.is_err());
    assert_eq!(b.pending_data().len(), 3);
    // Send raw bytes to a typed client as well.
    b.send_live(a.id(), "text", b"hi").await.unwrap();
    assert!(
        a.engine
            .transfers()
            .iter()
            .any(|t| t.text.as_deref() == Some("hi"))
    );
    a.engine.shutdown().await;
    b.shutdown().await;
}

fn battery(percent: u8, charging: bool) -> Option<Battery> {
    Some(Battery { percent, charging })
}

async fn start_with_battery(name: &str, home: &Path) -> Engine {
    let list = [laptop_content(), vec![content::BATTERY.into()]].concat();
    start_with(name, home, DeviceKind::Laptop, list).await
}

/// What `device` shows for the only device it is paired with.
fn shown(device: &Device) -> Option<Battery> {
    device.engine.peers()[0].battery
}

#[tokio::test(flavor = "multi_thread")]
async fn batteries_show_while_connected() {
    let [mut phone, mut laptop] = devices(["Phone", "Laptop"]).await;
    for (device, name) in [(&mut phone, "Phone"), (&mut laptop, "Laptop")] {
        device.engine.shutdown().await;
        device.engine = start_with_battery(name, device.home.path()).await;
    }
    pair(&phone, &laptop).await;

    // A level is no reason to connect, and without a connection nobody asks.
    phone.engine.set_battery(battery(80, false));
    tokio::time::sleep(QUIET).await;
    assert!(!laptop.engine.peers()[0].connected);
    assert!(!phone.engine.battery_wanted());

    phone.reaches(&laptop, "hello").await;
    assert!(phone.engine.battery_wanted() && laptop.engine.battery_wanted());
    eventually("on connecting", || shown(&laptop) == battery(80, false)).await;
    laptop.engine.set_battery(battery(50, true));
    eventually("the other way", || shown(&phone) == battery(50, true)).await;

    let mut events = laptop.engine.events();
    phone.engine.set_battery(battery(79, false));
    phone.engine.set_battery(battery(78, false));
    stays_quiet(&mut events, |_| true).await;
    phone.engine.set_battery(battery(77, false));
    eventually("a few percent", || shown(&laptop) == battery(77, false)).await;
    phone.engine.set_battery(battery(77, true));
    eventually("a charger", || shown(&laptop) == battery(77, true)).await;

    phone.engine.shutdown().await;
    eventually("no old level", || shown(&laptop).is_none()).await;
    phone.engine = start_with_battery("Phone", phone.home.path()).await;
    phone.reaches(&laptop, "back").await;
    assert_eq!(shown(&laptop), None, "it has not said anything yet");
    phone.engine.set_battery(battery(30, false));
    eventually("after a restart", || shown(&laptop) == battery(30, false)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_battery_goes_only_to_devices_that_show_it() {
    let [phone, server] = devices(["Phone", "Server"]).await;
    pair(&phone, &server).await;
    phone.engine.set_battery(battery(80, false));
    phone.reaches(&server, "hello").await;
    assert!(!phone.engine.battery_wanted());

    // It got a desktop.
    let mut events = server.engine.events();
    server
        .engine
        .set_receivable(&[content::BATTERY], true)
        .unwrap();
    eventually("shown", || shown(&server) == battery(80, false)).await;
    assert!(phone.engine.battery_wanted());

    server
        .engine
        .set_receivable(&[content::BATTERY], false)
        .unwrap();
    assert_eq!(
        shown(&server),
        None,
        "it would no longer be kept up to date"
    );
    eventually("no longer wanted", || !phone.engine.battery_wanted()).await;
    while events.try_recv().is_ok() {}
    phone.engine.set_battery(battery(50, false));
    stays_quiet(&mut events, |_| true).await;

    server
        .engine
        .set_receivable(&[content::BATTERY], true)
        .unwrap();
    eventually("caught up", || shown(&server) == battery(50, false)).await;
}

fn video(playing: bool, position_ms: u64) -> Media {
    Media {
        player: "browser".into(),
        app: "Browser".into(),
        title: "A long video".into(),
        artist: String::new(),
        playing,
        position_ms: Some(position_ms),
        duration_ms: Some(600_000),
        rate: 1.0,
        can_toggle: true,
        can_next: false,
        can_previous: false,
        can_seek: true,
    }
}

/// A phone, a tablet that plays something, and no computer.
async fn players() -> [Device; 2] {
    let mut out = Vec::new();
    for (name, kind) in [("Phone", DeviceKind::Phone), ("Tablet", DeviceKind::Tablet)] {
        let home = tempfile::tempdir().unwrap();
        let names = [content::MEDIA, content::MEDIA_CONTROL].map(Into::into);
        let list = [laptop_content(), names.into()].concat();
        let engine = start_with(name, home.path(), kind, list).await;
        out.push(Device { engine, home });
    }
    out.try_into().ok().unwrap()
}

fn plays(device: &Device) -> Option<Media> {
    device.engine.peers()[0].media.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_can_be_paused_from_another_device() {
    let [phone, tablet] = players().await;
    pair(&phone, &tablet).await;

    // It is no reason to connect.
    tablet.engine.set_media(Some(video(true, 5_000)));
    tokio::time::sleep(QUIET).await;
    assert!(!phone.engine.peers()[0].connected);
    assert!(!tablet.engine.media_wanted());
    let pause = || phone.engine.control_media(tablet.id(), MediaAction::Pause);
    assert!(pause().await.is_err(), "nothing is on show");

    phone.reaches(&tablet, "hello").await;
    assert!(tablet.engine.media_wanted());
    eventually("on connecting", || plays(&phone).is_some()).await;
    let first = plays(&phone).unwrap();
    assert!(
        first.playing && first.position_ms >= Some(5_000),
        "{first:?}"
    );

    // Time passes without another message, and small corrections are no news.
    let mut events = phone.engine.events();
    tokio::time::sleep(QUIET).await;
    let position = first.position_ms.unwrap() + QUIET.as_millis() as u64;
    assert!(plays(&phone).unwrap().position_ms.unwrap() >= position);
    tablet.engine.set_media(Some(video(true, position + 500)));
    stays_quiet(&mut events, |_| true).await;
    tablet.engine.set_media(Some(video(true, 300_000)));
    eventually("a jump", || {
        plays(&phone).unwrap().position_ms >= Some(300_000)
    })
    .await;

    let mut asked = tablet.engine.events();
    pause().await.unwrap();
    let control = until(&mut asked, |e| match e {
        Event::MediaControl { peer, control } => Some((peer, control)),
        _ => None,
    })
    .await;
    let expected = MediaControl {
        player: "browser".into(),
        action: MediaAction::Pause,
    };
    assert_eq!(control, (phone.id(), expected));
    tablet.engine.set_media(Some(video(false, 301_000)));
    eventually("paused", || plays(&phone) == Some(video(false, 301_000))).await;
    let seek = MediaAction::Seek { position_ms: 7 };
    phone.engine.control_media(tablet.id(), seek).await.unwrap();

    tablet.engine.set_media(None);
    eventually("closed", || plays(&phone).is_none()).await;
    // Nobody follows the players between two connections.
    tablet.engine.set_media(Some(video(false, 301_000)));
    eventually("paused a moment ago", || plays(&phone).is_some()).await;
    tablet.engine.set_media(None);
    eventually("closed again", || plays(&phone).is_none()).await;
    // It was paused before anyone could see it.
    let mut old = video(false, 0);
    old.player = "music".into();
    tablet.engine.set_media(Some(old));
    tokio::time::sleep(QUIET).await;
    assert_eq!(plays(&phone), None);

    // What ends while the phone has this switched off does not come back.
    tablet.engine.set_media(Some(video(true, 0)));
    eventually("shown", || plays(&phone).is_some()).await;
    let takes = |name| tablet.engine.peers()[0].receives.contains(name);
    phone.engine.set_features(Features {
        media: false,
        ..Features::default()
    });
    eventually("not taken", || !takes(content::MEDIA)).await;
    tablet.engine.set_media(None);
    tokio::time::sleep(QUIET).await;
    phone.engine.set_features(Features::default());
    eventually("still closed", || plays(&phone).is_none()).await;
    assert!(takes(content::MEDIA));
}

#[tokio::test(flavor = "multi_thread")]
async fn media_stays_with_the_devices_it_is_shared_with() {
    let [phone, tablet] = players().await;
    pair(&phone, &tablet).await;
    tablet.engine.set_media(Some(video(true, 0)));
    phone.reaches(&tablet, "hello").await;
    eventually("shown", || plays(&phone).is_some()).await;

    let off = Features {
        media: false,
        ..Features::default()
    };
    let control = |player: &str| json!({"player": player, "action": "pause"}).to_string();
    let press = async |player: &str| {
        let body = control(player);
        let sent = phone
            .engine
            .send_live(tablet.id(), "media_control", body.as_bytes());
        sent.await.is_ok()
    };
    assert!(press("browser").await);
    assert!(!press("music").await, "not what is on show");

    tablet.engine.set_peer_features(phone.id(), off).unwrap();
    eventually("hidden", || plays(&phone).is_none()).await;
    assert!(!tablet.engine.media_wanted());
    assert!(!press("browser").await, "not its business any more");

    tablet
        .engine
        .set_peer_features(phone.id(), Features::default())
        .unwrap();
    eventually("shown again", || plays(&phone).is_some()).await;
    tablet.engine.set_features(off);
    eventually("switched off", || plays(&phone).is_none()).await;
    assert!(!tablet.engine.media_wanted());
    let takes = |name| phone.engine.peers()[0].receives.contains(name);
    eventually("no controls", || !takes(content::MEDIA_CONTROL)).await;
}

/// They have no link most of the time, and no phone looks for them.
#[tokio::test(flavor = "multi_thread")]
async fn playing_something_connects_two_computers() {
    let [mut desk, mut couch] = devices(["Desk", "Couch"]).await;
    for (device, name) in [(&mut desk, "Desk"), (&mut couch, "Couch")] {
        device.engine.shutdown().await;
        let list = [laptop_content(), vec![content::MEDIA.into()]].concat();
        device.engine = start_with(name, device.home.path(), DeviceKind::Desktop, list).await;
    }
    pair(&desk, &couch).await;
    assert!(!desk.engine.peers()[0].connected);
    assert!(couch.engine.media_wanted());
    couch.engine.set_media(Some(video(false, 0)));
    tokio::time::sleep(QUIET).await;
    assert!(!desk.engine.peers()[0].connected);
    couch.engine.set_media(Some(video(true, 0)));
    eventually("shown", || plays(&desk).is_some()).await;

    // One that was off when it started sees the next track.
    desk.engine.shutdown().await;
    let list = [laptop_content(), vec![content::MEDIA.into()]].concat();
    desk.engine = start_with("Desk", desk.home.path(), DeviceKind::Desktop, list).await;
    // It listens on a new port, and nothing here looks that up.
    pair(&desk, &couch).await;
    assert!(!desk.engine.peers()[0].connected);
    let mut next = video(true, 0);
    next.title = "The next one".into();
    couch.engine.set_media(Some(next.clone()));
    eventually("the next one", || {
        plays(&desk).is_some_and(|m| m.title == next.title)
    })
    .await;
}

/// Devices update one by one, so the wire format has to stay.
#[tokio::test(flavor = "multi_thread")]
async fn older_devices_get_no_battery() {
    let [laptop, old] = devices(["Laptop", "Old phone"]).await;
    pair(&laptop, &old).await;
    old.engine.shutdown().await;
    laptop.engine.set_battery(battery(85, true));

    let old = Impostor::new(old.key()).await;
    let conn = old.0.connect(address(&laptop).await, b"selo-link/2").await;
    let conn = conn.unwrap();
    let hello = |extra: Value| {
        let mut device = json!({ "name": "Old phone", "kind": "phone", "addr": old.0.addr() });
        device
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({ "type": "hello", "device": device })
    };
    exchange(&conn, &hello(json!({}))).await.unwrap();
    assert!(!laptop.engine.battery_wanted());
    let offered = tokio::time::timeout(QUIET, conn.accept_bi()).await;
    assert!(offered.is_err(), "it would not know what to do with it");

    // After its update.
    exchange(&conn, &hello(json!({ "receives": { "battery": {} } }))).await;
    let (_send, mut recv) = conn.accept_bi().await.unwrap();
    let sent = recv.read_to_end(1000).await.unwrap();
    let n = u32::from_be_bytes(sent[..4].try_into().unwrap()) as usize;
    let (header, bytes) = sent[4..].split_at(n);
    let sent: Value = serde_json::from_slice(header).unwrap();
    assert_eq!(sent["type"], "data");
    assert_eq!(sent["capability"], "battery");
    assert_eq!(sent["size"], bytes.len());
    assert!(sent.get("payload").is_none());
    assert_eq!(
        serde_json::from_slice::<Value>(bytes).unwrap(),
        json!({"percent":85,"charging":true})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_receive_list_change_never_dials_an_offline_peer() {
    let [phone, mut laptop] = devices(["Phone", "Laptop"]).await;
    pair(&phone, &laptop).await;
    phone.reaches(&laptop, "warm").await;
    let takes = |name: &str| phone.engine.peers()[0].receives.contains(name);
    let away = |device: &Device| {
        let id = device.id();
        let known = phone.engine.peers();
        !known.iter().any(|p| p.id == id && p.connected)
    };

    laptop.engine.set_features(Features {
        notifications: false,
        ..Features::default()
    });
    eventually("it is off", || !takes(content::NOTIFICATION)).await;
    // An update that takes something new, and nobody sends a thing.
    laptop.engine.shutdown().await;
    eventually("it is away", || away(&laptop)).await;
    let mut list = laptop_content();
    list.push("org.example.todo".into());
    laptop.engine = start_with("Laptop", laptop.home.path(), DeviceKind::Laptop, list).await;
    // Neither startup nor an offline change should create a dial, push or sync job.
    laptop.engine.set_receivable(&["progress"], true).unwrap();
    assert!(!laptop.engine.is_pending());
    assert!(!needs_sync(&laptop.data()));
    tokio::time::sleep(QUIET).await;
    assert!(away(&laptop));
    assert!(!takes("org.example.todo"));
    let id = laptop.engine.send_text(phone.id(), "back".into()).unwrap();
    laptop
        .until_transfer(|t| t.id == id && t.phase == Phase::Done)
        .await;
    eventually("the next delivery updates both names", || {
        takes("org.example.todo") && takes("progress")
    })
    .await;
    laptop.engine.set_features(Features::default());
    eventually("it is on again", || takes(content::NOTIFICATION)).await;
    // Nor does a peer that never comes back keep a phone busy.
    assert!(!needs_sync(&laptop.data()));
}

#[tokio::test(flavor = "multi_thread")]
async fn call_talking_delivers_and_late_talking_after_end_is_dropped() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    let mut events = b.engine.events();
    let call = |phase| CallAlert {
        id: "call-talking-1".into(),
        caller: "Dana".into(),
        app: "Phone".into(),
        phase,
        timestamp_ms: 1,
    };
    for phase in [CallPhase::Ringing, CallPhase::Talking, CallPhase::Ended] {
        a.engine.push_call(call(phase));
        let got = until(&mut events, |e| match e {
            Event::Call(c) => Some(c),
            _ => None,
        })
        .await;
        assert_eq!(got.call, call(phase));
    }
    a.engine.push_call(call(CallPhase::Talking));
    stays_quiet(&mut events, |e| matches!(e, Event::Call(_))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_greeting_identifies_clipboard_catch_up() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    a.engine
        .set_clipboard("earlier".into(), None, true)
        .unwrap();
    let mut events = b.engine.events();
    pair(&a, &b).await;
    a.reaches(&b, "hello").await;
    let copy = until(&mut events, |e| match e {
        Event::Clipboard(c) => Some(c),
        _ => None,
    })
    .await;
    assert!(copy.from_greeting);
    assert_eq!(copy.item.text, "earlier");
}

#[tokio::test(flavor = "multi_thread")]
async fn live_clipboard_ignores_clock_skew_while_greeting_keeps_order() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    let mut events = b.engine.events();
    let wake = |id: &str, text: &str, timestamp_ms: u64| {
        json!({
            "from": { "id": a.id(), "addrs": [] },
            "ready": false,
            "payload": WakePayload::Clipboard {
                from_name: "Ana".into(),
                item: Clipboard {
                    id: id.into(),
                    text: text.into(),
                    timestamp_ms,
                    origin: a.id(),
                },
            }
        })
        .to_string()
        .into_bytes()
    };

    // Newer local clock timestamp stored first.
    b.engine
        .handle_wake(&wake("c1", "first", 1_000_000))
        .unwrap();
    let first = until(&mut events, |e| match e {
        Event::Clipboard(c) => Some(c),
        _ => None,
    })
    .await;
    assert_eq!(first.item.text, "first");

    // Live update with an earlier sender timestamp is still applied,
    // without regressing the stored timestamp.
    b.engine.handle_wake(&wake("c2", "second", 500)).unwrap();
    let second = until(&mut events, |e| match e {
        Event::Clipboard(c) => Some(c),
        _ => None,
    })
    .await;
    assert_eq!(second.item.text, "second");
    assert!(!second.from_greeting);
    assert_eq!(second.item.timestamp_ms, 1_000_000);

    // Exact duplicate is dropped.
    b.engine
        .handle_wake(&wake("c3", "second", 2_000_000))
        .unwrap();
    stays_quiet(&mut events, |e| matches!(e, Event::Clipboard(_))).await;

    // Older greeting is still ignored when a device reconnects.
    let [c, d] = devices(["Cal", "Dee"]).await;
    // Set before pairing so it travels only inside the later Hello greeting.
    c.engine.set_clipboard("old".into(), None, true).unwrap();
    pair(&c, &d).await;
    let mut d_events = d.engine.events();
    d.engine
        .handle_wake(
            &json!({
                "from": { "id": c.id(), "addrs": [] },
                "ready": false,
                "payload": WakePayload::Clipboard {
                    from_name: "Cal".into(),
                    item: Clipboard {
                        id: "d1".into(),
                        text: "newer".into(),
                        timestamp_ms: u64::MAX / 2,
                        origin: c.id(),
                    },
                }
            })
            .to_string()
            .into_bytes(),
        )
        .unwrap();
    let newer = until(&mut d_events, |e| match e {
        Event::Clipboard(c) => Some(c),
        _ => None,
    })
    .await;
    assert_eq!(newer.item.text, "newer");
    c.reaches(&d, "hello").await;
    stays_quiet(
        &mut d_events,
        |e| matches!(e, Event::Clipboard(c) if c.item.text == "old"),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn send_clipboard_now_reports_delivery_count() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    let mut events = b.engine.events();

    let delivered = a
        .engine
        .send_clipboard_now("hello".into(), None, true)
        .await
        .unwrap();
    assert_eq!(delivered, 1);
    let got = until(&mut events, |e| match e {
        Event::Clipboard(c) => Some(c),
        _ => None,
    })
    .await;
    assert_eq!(got.item.text, "hello");

    b.engine.shutdown().await;
    let delivered = a
        .engine
        .send_clipboard_now("offline".into(), None, true)
        .await
        .unwrap();
    assert_eq!(delivered, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_send_clipboard_now_coalesces() {
    let [a, b] = devices(["Ana", "Ben"]).await;
    pair(&a, &b).await;
    b.engine.shutdown().await;

    let started = std::time::Instant::now();
    let (r1, r2, r3) = tokio::join!(
        a.engine.send_clipboard_now("one".into(), None, true),
        a.engine.send_clipboard_now("two".into(), None, true),
        a.engine.send_clipboard_now("three".into(), None, true),
    );
    let elapsed = started.elapsed();
    assert_eq!((r1.unwrap(), r2.unwrap(), r3.unwrap()), (0, 0, 0));
    assert!(
        elapsed < Duration::from_secs(26),
        "concurrent link attempts serialized instead of coalescing: {elapsed:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn notification_app_choices_are_local_and_survive_restarts() {
    let [phone, mut laptop, tablet] = devices(["Phone", "Laptop", "Tablet"]).await;
    pair(&phone, &laptop).await;
    pair(&phone, &tablet).await;
    let mut on_laptop = laptop.engine.events();
    let mut on_tablet = tablet.engine.events();
    let note = |e: Event| match e {
        Event::Notification(n) => Some(n.notification),
        _ => None,
    };

    // Sending a selection must never fall back to broadcasting.
    phone
        .engine
        .push_notification_to(message("one", "first"), Some(&[laptop.id()]));
    assert_eq!(until(&mut on_laptop, note).await.id, "one");
    stays_quiet(&mut on_tablet, |e| matches!(e, Event::Notification(_))).await;
    let apps = laptop.engine.notification_apps(phone.id()).unwrap();
    assert_eq!(apps.apps["org.example.chat"], ("Chat".to_owned(), true));
    laptop
        .engine
        .set_notification_app(phone.id(), Some("org.example.chat"), false)
        .unwrap();
    laptop.engine.shutdown().await;
    laptop.engine = start("Laptop", laptop.home.path()).await;
    // The phone may still have the laptop's pre-restart address.
    laptop.reaches(&phone, "here").await;
    let mut on_laptop = laptop.engine.events();
    phone.engine.push_notification(message("two", "second"));
    assert_eq!(until(&mut on_tablet, note).await.id, "two");
    stays_quiet(&mut on_laptop, |e| matches!(e, Event::Notification(_))).await;

    // A different application can have the exact same display name.
    let mut other = message("three", "never save this");
    other.app_id = "org.example.other".into();
    phone.engine.push_notification(other);
    assert_eq!(until(&mut on_laptop, note).await.id, "three");
    assert!(!laptop.state().to_string().contains("never save this"));
    laptop
        .engine
        .set_notification_app(phone.id(), None, false)
        .unwrap();
    let mut new = message("four", "hidden");
    new.app_id = "org.example.new".into();
    phone.engine.push_notification(new);
    stays_quiet(&mut on_laptop, |e| matches!(e, Event::Notification(_))).await;
    let apps = laptop.engine.notification_apps(phone.id()).unwrap();
    assert!(apps.block_new);
    assert!(!apps.apps["org.example.new"].1);
    laptop
        .engine
        .set_notification_app(phone.id(), Some("org.example.chat"), true)
        .unwrap();
    phone.engine.push_notification(message("five", "allowed"));
    assert_eq!(until(&mut on_laptop, note).await.id, "five");

    phone
        .engine
        .set_peer_features(
            laptop.id(),
            Features {
                notifications: false,
                ..Features::default()
            },
        )
        .unwrap();
    phone
        .engine
        .push_notification_to(message("six", "disabled"), Some(&[laptop.id()]));
    stays_quiet(&mut on_laptop, |e| matches!(e, Event::Notification(_))).await;
}

#[test]
fn older_notifications_keep_their_package_identity() {
    let old: RemoteNotification = serde_json::from_value(json!({
        "id": "0|org.example.chat|1|null|1234", "app": "Chat",
        "title": "Dana", "text": "hello", "timestamp_ms": 123
    }))
    .unwrap();
    assert_eq!(old.clamped().app_id, "org.example.chat");
}

/// A message with a reply field and a plain button.
fn answerable(id: &str) -> RemoteNotification {
    let button = |id: &str, title: &str, reply| NotificationButton {
        id: id.into(),
        title: title.into(),
        reply,
    };
    RemoteNotification {
        buttons: vec![
            button("0", "Reply", true),
            button("1", "Mark as read", false),
        ],
        ..message(id, "Lunch?")
    }
}

/// A phone that lets others press the buttons of its notifications.
async fn start_answering(home: &Path) -> Engine {
    let mut list = laptop_content();
    list.push(content::NOTIFICATION_ACTION.into());
    start_with("Phone", home, DeviceKind::Phone, list).await
}

async fn answering_phone() -> Device {
    let home = tempfile::tempdir().unwrap();
    let engine = start_answering(home.path()).await;
    Device { engine, home }
}

fn reply(id: &str, text: &str) -> NotificationAction {
    NotificationAction {
        id: id.into(),
        notification: "m1".into(),
        button: "0".into(),
        text: Some(text.into()),
    }
}

/// Runs what a phone's client does, with `answer` as its outcome.
fn client(phone: &Device, answer: Result<(), String>) -> mpsc::UnboundedReceiver<ActionEvent> {
    let mut events = phone.engine.events();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            if let Event::NotificationAction(event) = event {
                event.finish(answer.clone());
                let _ = tx.send(event);
            }
        }
    });
    rx
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_reaches_the_phone_exactly_once() {
    let mut phone = answering_phone().await;
    let laptop = Device::new("Laptop").await;
    pair(&phone, &laptop).await;
    let mut shown = laptop.engine.events();
    phone.engine.push_notification(answerable("m1"));
    let got = until(&mut shown, |e| match e {
        Event::Notification(n) => Some(n.notification),
        _ => None,
    })
    .await;
    assert_eq!(got, answerable("m1"));

    let mut pressed = client(&phone, Ok(()));
    let act = |action| laptop.engine.act_on_notification(phone.id(), action);
    act(reply("r1", "Yes")).await.unwrap();
    let event = pressed.recv().await.unwrap();
    assert_eq!(event.peer, laptop.id());
    assert_eq!(event.action, reply("r1", "Yes"));

    // The laptop missed the answer and asks again: at the same time as another
    // try, and after the phone has restarted.
    let (first, second) = tokio::join!(act(reply("r2", "No")), act(reply("r2", "No")));
    first.unwrap();
    second.unwrap();
    assert_eq!(pressed.recv().await.unwrap().action.id, "r2");
    phone.engine.shutdown().await;
    phone.engine = start_answering(phone.home.path()).await;
    phone.reaches(&laptop, "back").await;
    let mut pressed_again = client(&phone, Ok(()));
    laptop
        .engine
        .act_on_notification(phone.id(), reply("r2", "No"))
        .await
        .unwrap();
    assert!(pressed.try_recv().is_err());
    assert!(pressed_again.try_recv().is_err());
    assert!(!phone.state().to_string().contains("Yes"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_reply_says_so_and_can_be_repeated() {
    let phone = answering_phone().await;
    let laptop = Device::new("Laptop").await;
    pair(&phone, &laptop).await;
    let act = async |action| {
        let result = laptop.engine.act_on_notification(phone.id(), action).await;
        result.map_err(|e| e.to_string())
    };

    // Nobody is there to do it.
    assert!(
        act(reply("r1", "Yes"))
            .await
            .unwrap_err()
            .starts_with("Not sent.")
    );
    let mut pressed = client(&phone, Err("This notification is gone.".into()));
    assert_eq!(
        act(reply("r1", "Yes")).await.unwrap_err(),
        "Not sent. This notification is gone."
    );
    // It was not done, so the same one may still go through later.
    act(reply("r1", "Yes")).await.unwrap_err();
    assert_eq!(pressed.recv().await.unwrap().action.id, "r1");
    assert_eq!(pressed.recv().await.unwrap().action.id, "r1");

    // A device that is no longer sent notifications cannot act on them.
    phone
        .engine
        .set_peer_features(
            laptop.id(),
            Features {
                notifications: false,
                ..Features::default()
            },
        )
        .unwrap();
    act(reply("r2", "Yes")).await.unwrap_err();
    assert!(pressed.try_recv().is_err());

    phone.engine.shutdown().await;
    assert_eq!(
        act(reply("r3", "Yes")).await.unwrap_err(),
        "Not sent. Phone can’t be reached."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn buttons_only_come_from_devices_that_can_press_them() {
    let [phone, laptop] = devices(["Phone", "Laptop"]).await;
    pair(&phone, &laptop).await;
    let mut shown = laptop.engine.events();
    let buttons = |e: Event| match e {
        Event::Notification(n) => Some(n.notification.buttons.len()),
        _ => None,
    };
    let takes = || {
        laptop.engine.peers()[0]
            .receives
            .contains(content::NOTIFICATION_ACTION)
    };

    // The default, and what every older version is.
    assert!(!takes());
    phone.engine.push_notification(answerable("m1"));
    assert_eq!(until(&mut shown, buttons).await, 0);
    let mut pressed = client(&phone, Ok(()));
    let act = |id| {
        laptop
            .engine
            .act_on_notification(phone.id(), reply(id, "Yes"))
    };
    let error = act("r1").await.unwrap_err().to_string();
    assert!(error.contains("replies to notifications"), "{error}");

    phone
        .engine
        .set_receivable(&[content::NOTIFICATION_ACTION], true)
        .unwrap();
    eventually("the laptop hears about it", takes).await;
    phone.engine.push_notification(answerable("m2"));
    assert_eq!(until(&mut shown, buttons).await, 2);

    // Switching notifications off on the phone takes this with it.
    phone.engine.set_features(Features {
        notifications: false,
        ..Features::default()
    });
    eventually("the laptop hears about that too", || !takes()).await;
    act("r2").await.unwrap_err();
    assert!(pressed.try_recv().is_err());
}

#[test]
fn versions_without_buttons_understand_each_other() {
    let plain = serde_json::to_value(message("m1", "Hi")).unwrap();
    assert!(plain.get("buttons").is_none());
    let old: RemoteNotification = serde_json::from_value(plain).unwrap();
    assert!(old.buttons.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_targeted_clipboard_stays_private_on_reconnect() {
    let [a, b, mut c] = mesh().await;
    c.engine.shutdown().await;
    a.engine
        .set_clipboard("only for Ben".into(), Some(vec![b.id()]), true)
        .unwrap();
    eventually("Ben receives it", || b.engine.latest_clipboard().is_some()).await;
    c.engine = start("Cleo", c.home.path()).await;
    let mut events = c.engine.events();
    c.engine.probe();
    eventually("both peers reconnected", || {
        c.engine.peers().iter().all(|p| p.connected)
    })
    .await;
    stays_quiet(&mut events, is_clipboard).await;
    assert!(c.engine.latest_clipboard().is_none());
}

/// Looks like a PNG to the engine, which does not decode images.
fn png(len: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend((bytes.len()..len).map(|i| (i % 251) as u8));
    bytes
}

fn image(event: Event) -> Option<ClipboardImageEvent> {
    match event {
        Event::ClipboardImage(image) => Some(image),
        _ => None,
    }
}

fn is_copied(event: &Event) -> bool {
    matches!(event, Event::Clipboard(_) | Event::ClipboardImage(_))
}

const IMAGE: &[&str] = &[content::CLIPBOARD_IMAGE];

#[tokio::test(flavor = "multi_thread")]
async fn a_copied_image_reaches_the_devices_that_take_it() {
    let [a, b, c] = mesh().await;
    a.engine.set_receivable(IMAGE, true).unwrap();
    b.engine.set_receivable(IMAGE, true).unwrap();
    let ben_takes = |on| {
        let ben = a.engine.peers().into_iter().find(|p| p.id == b.id());
        ben.unwrap().receives.contains(content::CLIPBOARD_IMAGE) == on
    };
    eventually("Ana knows that Ben takes images", || ben_takes(true)).await;
    let [mut at_a, mut at_b, mut at_c] = [&a, &b, &c].map(|d| d.engine.events());

    let copied = png(3_000_000);
    let send = |bytes: &[u8]| a.engine.set_clipboard_image(bytes.into(), None, false);
    send(&copied).unwrap();
    let got = until(&mut at_b, image).await;
    assert_eq!((got.peer, got.peer_name.as_str()), (a.id(), "Ana"));
    assert_eq!(got.mime, "image/png");
    assert_eq!(std::fs::read(&got.path).unwrap(), copied);
    // Its own clipboard watcher now reports the same image.
    let echo = b.engine.set_clipboard_image(copied.clone(), None, false);
    echo.unwrap();
    // Too large to send unasked.
    send(&png(16 * 1024 * 1024 + 1)).unwrap();
    for events in [&mut at_a, &mut at_b, &mut at_c] {
        stays_quiet(events, is_copied).await;
    }

    // Only the newest one stays on disk, and none after a text.
    let jpeg = b"\xff\xd8\xff\xe0 and so on";
    send(jpeg).unwrap();
    let next = until(&mut at_b, image).await;
    assert_eq!(next.mime, "image/jpeg");
    assert!(next.path.exists() && !got.path.exists());
    a.engine.set_clipboard("text".into(), None, false).unwrap();
    until(&mut at_b, |e| is_clipboard(&e).then_some(())).await;
    until(&mut at_c, |e| is_clipboard(&e).then_some(())).await;
    assert!(!next.path.exists());

    let ask = |bytes: &[u8], to: Option<&Device>| {
        let to = to.map(|device| vec![device.id()]);
        let sent = a.engine.set_clipboard_image(bytes.into(), to, true);
        sent.map_err(|e| e.to_string())
    };
    let error = ask(&copied, Some(&c)).unwrap_err();
    assert_eq!(error, "Cleo doesn’t accept copied images right now");
    assert!(ask(b"GIF89a", None).is_err());
    let error = ask(&png(64 * 1024 * 1024 + 1), None).unwrap_err();
    assert!(error.contains("Send it as a file"), "{error}");
    // Again, because the user asks for it.
    ask(&copied, None).unwrap();
    until(&mut at_b, image).await;

    // The switch for copied text also covers images.
    b.engine.set_features(Features {
        clipboard: false,
        ..Features::default()
    });
    eventually("Ana hears that it is off", || ben_takes(false)).await;
    let error = ask(&copied, None).unwrap_err();
    assert!(error.contains("None of your devices"), "{error}");
    send(&png(100)).unwrap();
    b.engine.set_features(Features::default());
    eventually("Ana hears that it is on", || ben_takes(true)).await;
    let private = Features {
        clipboard: false,
        ..Features::default()
    };
    a.engine.set_peer_features(b.id(), private).unwrap();
    send(&png(200)).unwrap();
    for events in [&mut at_a, &mut at_b, &mut at_c] {
        stays_quiet(events, |e| matches!(e, Event::ClipboardImage(_))).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_greeting_does_not_replace_an_image_with_older_text() {
    let [a, mut b, c] = mesh().await;
    b.engine.set_receivable(IMAGE, true).unwrap();
    eventually("Ana knows that Ben takes images", || {
        let peers = a.engine.peers();
        let ben = peers.iter().find(|p| p.id == b.id());
        ben.unwrap().receives.contains(content::CLIPBOARD_IMAGE)
    })
    .await;
    let sent = a.engine.send_clipboard_now("before".into(), None, false);
    assert_eq!(sent.await.unwrap(), 2);
    let sent = a.engine.send_clipboard_image_now(png(1000), None, true);
    assert_eq!(sent.await.unwrap(), 1);
    b.engine.shutdown().await;
    let takes = [
        &["file", "text", "clipboard", "notification", "call"][..],
        IMAGE,
    ]
    .concat();
    let takes = takes.into_iter().map(Into::into).collect();
    b.engine = start_with("Ben", b.home.path(), DeviceKind::Laptop, takes).await;
    let mut at_b = b.engine.events();
    b.engine.probe();
    eventually("Ben is back", || {
        b.engine.peers().iter().all(|p| p.connected)
    })
    .await;
    stays_quiet(&mut at_b, is_copied).await;
    // Cleo has no image to lose.
    c.engine.shutdown().await;
    let c = start("Cleo", c.home.path()).await;
    c.probe();
    eventually("Cleo catches up", || {
        c.latest_clipboard()
            .is_some_and(|c| c.item.text == "before")
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_phone_keeps_its_image_against_older_text() {
    let [a, mut b, c] = mesh().await;
    b.engine.set_receivable(IMAGE, true).unwrap();
    eventually("Ana knows that Ben takes images", || {
        let peers = a.engine.peers();
        let ben = peers.iter().find(|p| p.id == b.id());
        ben.unwrap().receives.contains(content::CLIPBOARD_IMAGE)
    })
    .await;
    // Cleo does not take images and still holds its own older text for greetings.
    let sent = c
        .engine
        .send_clipboard_now("long before".into(), None, false);
    assert_eq!(sent.await.unwrap(), 2);
    let sent = a.engine.send_clipboard_image_now(png(1000), None, true);
    assert_eq!(sent.await.unwrap(), 1);
    b.engine.shutdown().await;
    let takes = [
        &["file", "text", "clipboard", "notification", "call"][..],
        IMAGE,
    ]
    .concat();
    let takes = takes.into_iter().map(Into::into).collect();
    b.engine = start_with("Ben", b.home.path(), DeviceKind::Phone, takes).await;
    let mut at_b = b.engine.events();
    b.engine.probe();
    eventually("Ben is back", || {
        b.engine.peers().iter().all(|p| p.connected)
    })
    .await;
    stays_quiet(&mut at_b, is_copied).await;
}
