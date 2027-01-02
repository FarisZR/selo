//! Real engines talking over loopback.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use selo_engine::{
    Config, DataBody, DeviceKind, Direction, Engine, Event, Network, Phase, Transfer,
};
use tempfile::TempDir;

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

    async fn restart(&mut self, name: &str) {
        self.engine.shutdown().await;
        self.engine = start(name, self.home.path()).await;
    }

    fn received(&self, name: &str) -> std::path::PathBuf {
        self.home.path().join("in").join(name)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = self.home.path().join("out").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    async fn until(&self, what: &str, check: impl Fn(&Transfer) -> bool) -> Arc<Transfer> {
        let mut events = self.engine.events();
        let work = async {
            loop {
                if let Some(t) = self.engine.transfers().into_iter().find(|t| check(t)) {
                    return t;
                }
                let _ = tokio::time::timeout(Duration::from_millis(100), events.recv()).await;
            }
        };
        match tokio::time::timeout(Duration::from_secs(30), work).await {
            Ok(t) => t,
            Err(_) => panic!("timed out: {what}; have {:#?}", self.engine.transfers()),
        }
    }
}

async fn start(name: &str, home: &Path) -> Engine {
    start_with(name, home, &["file", "text"]).await
}

async fn start_with(name: &str, home: &Path, receives: &[&str]) -> Engine {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    Engine::start(Config {
        data_dir: home.join("data"),
        download_dir: home.join("in"),
        default_name: name.into(),
        kind: DeviceKind::Laptop,
        receives: receives.iter().map(|name| (*name).into()).collect(),
        mark: None,
        network: Network::Local,
        resident: true,
    })
    .await
    .unwrap()
}

async fn paired() -> (Device, Device) {
    let (a, b) = tokio::join!(Device::new("Ana"), Device::new("Ben"));
    let link = a.engine.start_pairing().await.unwrap();
    let peer = b.engine.pair(&link).await.unwrap();
    assert_eq!(peer.name, "Ana");
    for _ in 0..50 {
        if !a.engine.peers().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(a.engine.peers()[0].name, "Ben");
    (a, b)
}

/// Bytes that differ everywhere, so a misplaced chunk is noticed.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn file_metadata_works_with_either_handler_and_one_body() {
    let a = Device::new("Laptop").await;
    let home = tempfile::tempdir().unwrap();
    let names = ["file".to_owned(), "clipboard_image".to_owned()];
    let b = Engine::start_with_inbox(
        Config {
            data_dir: home.path().join("data"),
            download_dir: home.path().join("in"),
            default_name: "Reader".into(),
            kind: DeviceKind::Tablet,
            receives: names.to_vec(),
            mark: None,
            network: Network::Local,
            resident: true,
        },
        &names,
    )
    .await
    .unwrap();
    a.engine
        .pair(&b.start_pairing().await.unwrap())
        .await
        .unwrap();
    let paths = [a.file("one", b"abc"), a.file("two", b"def")];
    let id = a.engine.send_paths(b.id(), &paths).unwrap();
    a.until("stream received", |t| t.id == id && t.phase == Phase::Done)
        .await;
    let item = b.next_data().await.unwrap();
    assert_eq!(item.metadata[0]["path"], "one");
    assert_eq!(item.metadata[1]["path"], "two");
    let DataBody::File(path) = item.payload else {
        panic!("expected a stream")
    };
    assert_eq!(std::fs::read(path).unwrap(), b"abcdef");
    assert_eq!(walk_size(b.download_dir()), 0);
    b.acknowledge_data(a.engine.id(), "file", &item.id).unwrap();

    // The opposite direction uses the native adapter, both eager and resumed.
    for size in [3, 300_000] {
        let body = noise(size);
        let name = format!("book-{size}");
        let metadata = serde_json::json!([
            {"path":name,"size":2},
            {"path":format!("{name}-rest"),"size":size - 2}
        ]);
        b.send_live_with_metadata(a.engine.id(), "file", &body, metadata)
            .await
            .unwrap();
        assert_eq!(std::fs::read(a.received(&name)).unwrap(), body[..2]);
        assert_eq!(
            std::fs::read(a.received(&format!("{name}-rest"))).unwrap(),
            body[2..]
        );
    }
    a.engine.shutdown().await;
    b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sends_files_folders_and_text_both_ways() {
    let (a, b) = paired().await;
    let big = noise(5_000_000);
    let paths = [
        a.file("photo.jpg", &big),
        a.file("empty.txt", b""),
        a.file("trip/day 1/a.txt", b"one")
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned(),
    ];
    a.engine.send_paths(b.engine.id(), &paths).unwrap();
    let got = b.until("received", |t| t.phase == Phase::Done).await;
    assert_eq!(got.names, ["photo.jpg", "empty.txt", "trip"]);
    assert_eq!(got.saved.len(), 3);
    assert_eq!(std::fs::read(b.received("photo.jpg")).unwrap(), big);
    assert_eq!(std::fs::read(b.received("empty.txt")).unwrap(), b"");
    assert_eq!(
        std::fs::read(b.received("trip/day 1/a.txt")).unwrap(),
        b"one"
    );
    let sent = a.until("sent", |t| t.phase == Phase::Done).await;
    assert_eq!((sent.bytes_done, sent.direct), (5_000_003, true));

    b.engine
        .send_text(a.engine.id(), "https://example.com".into())
        .unwrap();
    let text = a
        .until("text", |t| {
            t.direction == Direction::Receive && t.phase == Phase::Done
        })
        .await;
    assert_eq!(text.text.as_deref(), Some("https://example.com"));
}

#[tokio::test(flavor = "multi_thread")]
async fn sends_a_large_folder_with_one_open_source_at_a_time() {
    let (a, b) = paired().await;
    for n in 0..800 {
        a.file(&format!("album/{n}"), n.to_string().as_bytes());
    }
    let path = a.home.path().join("out/album");
    let id = a.engine.send_paths(b.engine.id(), &[path]).unwrap();
    let sent = a
        .until("folder sent", |t| t.id == id && t.phase.is_final())
        .await;
    assert_eq!(sent.phase, Phase::Done);
    assert_eq!(std::fs::read_dir(b.received("album")).unwrap().count(), 800);
    assert_eq!(std::fs::read(b.received("album/799")).unwrap(), b"799");
}

#[tokio::test(flavor = "multi_thread")]
async fn last_seen_survives_restart_without_a_live_connection() {
    let (mut a, b) = paired().await;
    let paired_at = a.engine.peers()[0].last_seen_ms.unwrap();
    let id = a.engine.send_text(b.engine.id(), "hello".into()).unwrap();
    a.until("sent", |t| t.id == id && t.phase == Phase::Done)
        .await;
    b.engine.shutdown().await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while a.engine.peers()[0].connected
            || a.engine.peers()[0].last_seen_ms.unwrap() <= paired_at
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let seen = a.engine.peers()[0].last_seen_ms.unwrap();
    a.restart("Ana").await;
    let peer = &a.engine.peers()[0];
    assert!(!peer.connected);
    assert_eq!(peer.last_seen_ms, Some(seen));
}

#[tokio::test(flavor = "multi_thread")]
async fn preserves_file_dates_in_a_folder() {
    let (a, b) = paired().await;
    let files = [
        ("photo.jpg", b"photo".as_slice(), 1_000_000_000),
        ("empty.txt", b"", 0),
    ];
    for (name, bytes, seconds) in files {
        let path = a.file(&format!("trip/{name}"), bytes);
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }
    a.engine
        .send_paths(b.engine.id(), &[a.home.path().join("out/trip")])
        .unwrap();
    b.until("received", |t| t.phase == Phase::Done).await;
    for (name, _, seconds) in files {
        let meta = std::fs::metadata(b.received(&format!("trip/{name}"))).unwrap();
        assert_eq!(
            meta.modified().unwrap(),
            std::time::UNIX_EPOCH + Duration::from_secs(seconds)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn resumes_after_the_receiver_restarts() {
    let (a, mut b) = paired().await;
    let data = noise(300_000_000);
    let path = a.file("film.mkv", &data);
    let id = a.engine.send_paths(b.engine.id(), &[path]).unwrap();
    b.until("halfway", |t| t.bytes_done > 20_000_000).await;
    b.restart("Ben").await;
    let partial = walk_size(&b.received(".selo-partial"));
    assert!(
        partial > 10_000_000 && partial < 300_000_000,
        "kept {partial}"
    );

    b.engine.probe();
    b.until("finished", |t| t.phase == Phase::Done).await;
    a.until("confirmed", |t| t.id == id && t.phase == Phase::Done)
        .await;
    assert!(std::fs::read(b.received("film.mkv")).unwrap() == data);
    assert!(!b.received(".selo-partial").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn resumes_after_the_sender_restarts() {
    let (mut a, b) = paired().await;
    let data = noise(300_000_000);
    let path = a.file("film.mkv", &data);
    a.engine.send_paths(b.engine.id(), &[path]).unwrap();
    b.until("halfway", |t| t.bytes_done > 20_000_000).await;
    a.restart("Ana").await;
    // The receiver kept what it had: the first thing it reports is not zero.
    let resumed = b
        .until("resumed", |t| {
            t.phase == Phase::Active || t.phase == Phase::Done
        })
        .await;
    assert!(resumed.bytes_done > 10_000_000, "{resumed:?}");
    b.until("finished", |t| t.phase == Phase::Done).await;
    assert_eq!(b.engine.transfers().len(), 1);
    assert!(std::fs::read(b.received("film.mkv")).unwrap() == data);
}

#[test]
fn notices_a_receiver_that_vanished() {
    let runtime = || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
    };
    let (sender, receiver) = (runtime(), runtime());
    let home = tempfile::tempdir().unwrap();
    let a = sender.block_on(Device::new("Ana"));
    let b = receiver.block_on(start("Ben", home.path()));
    let link = sender.block_on(a.engine.start_pairing()).unwrap();
    receiver.block_on(async {
        b.pair(&link).await.unwrap();
        b.send_text(a.engine.id(), "hello".into()).unwrap();
        a.until("linked", |t| t.phase == Phase::Done).await;
    });
    // Like a killed app: nothing is closed and nobody is told.
    receiver.shutdown_background();
    std::mem::forget(b);

    sender.block_on(async {
        assert!(a.engine.peers()[0].connected);
        let peer = a.engine.peers()[0].id;
        a.engine.send_text(peer, "still there?".into()).unwrap();
        let sent = Instant::now();
        while a.engine.peers()[0].connected {
            assert!(
                sent.elapsed() < Duration::from_secs(4),
                "trusts a dead link"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let b = start("Ben", home.path()).await;
        b.probe();
        a.until("delivered", |t| {
            t.direction == Direction::Send && t.phase == Phase::Done
        })
        .await;
        assert!(
            sent.elapsed() < Duration::from_secs(8),
            "{:?}",
            sent.elapsed()
        );
    });
}

fn walk_size(dir: &Path) -> u64 {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(e) => panic!("{e}"),
    };
    entries
        .flatten()
        .map(|e| {
            let Ok(kind) = e.file_type() else {
                return 0;
            };
            if kind.is_dir() {
                walk_size(&e.path())
            } else {
                // On NTFS the directory listing can still report the initial zero length.
                std::fs::File::open(e.path())
                    .and_then(|f| f.metadata())
                    .map_or(0, |m| m.len())
            }
        })
        .sum()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_inbox_holds_the_send_until_there_is_room() {
    let (a, b) = tokio::join!(Device::new("Laptop"), Device::new("Reader"));
    b.engine.set_receivable(&["progress"], true).unwrap();
    let peer = a
        .engine
        .pair(&b.engine.start_pairing().await.unwrap())
        .await
        .unwrap()
        .id;
    for _ in 0..256 {
        a.engine
            .send_live(peer, "progress", b"earlier")
            .await
            .unwrap();
    }

    let error = a
        .engine
        .send_live(peer, "progress", b"full")
        .await
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<selo_engine::Refused>()
            .unwrap()
            .code
            .as_deref(),
        Some("busy")
    );
    let started = Instant::now();
    let id = a.engine.send_data(peer, "progress", b"latest").unwrap();
    a.until("full inbox", |t| t.id == id && t.phase == Phase::Waiting)
        .await;
    assert!(a.engine.peers()[0].connected);
    assert!(selo_engine::queued_for_anyone(&a.home.path().join("data")));
    let oldest = b.engine.next_data().await.unwrap();
    b.engine
        .acknowledge_data(oldest.peer, &oldest.capability, &oldest.id)
        .unwrap();
    a.until("room for one", |t| t.id == id && t.phase == Phase::Done)
        .await;
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "skipped backoff"
    );
    let items = b.engine.pending_data();
    assert_eq!(items.len(), 256);
    assert_eq!(items.last().unwrap().id, id);
    assert_eq!(
        items.last().unwrap().payload,
        DataBody::Bytes(b"latest".to_vec())
    );
    a.engine.shutdown().await;
    b.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_explicit_send_can_be_first_to_discover_a_new_capability() {
    for mode in ["inline", "large", "path", "live"] {
        let (a, b) = tokio::join!(Device::new("Laptop"), Device::new("Reader"));
        for device in [&a, &b] {
            device
                .engine
                .set_receivable(&["file", "text"], false)
                .unwrap();
        }
        let peer = a
            .engine
            .pair(&b.engine.start_pairing().await.unwrap())
            .await
            .unwrap()
            .id;
        b.engine.set_receivable(&["progress"], true).unwrap();
        let known = &a.engine.peers()[0];
        assert!(!known.connected && known.receives.is_empty());
        assert!(b.engine.peers()[0].receives.is_empty());

        assert!(a.engine.send_data(peer, "Bad name", b"").is_err());
        assert!(a.engine.transfers().is_empty());
        let body = if mode == "large" {
            noise(300_000)
        } else {
            b"page 12".to_vec()
        };
        let queued = match mode {
            "live" => {
                a.engine.send_live(peer, "progress", &body).await.unwrap();
                None
            }
            "path" => {
                let path = a.file("progress", &body);
                Some(a.engine.send_data_path(peer, "progress", &path).unwrap())
            }
            _ => Some(a.engine.send_data(peer, "progress", &body).unwrap()),
        };
        if let Some(id) = queued {
            a.until(mode, |t| t.id == id && t.phase == Phase::Done)
                .await;
        }
        assert!(a.engine.peers()[0].receives.contains("progress"));
        let items = b.engine.pending_data();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].capability, "progress");
        match &items[0].payload {
            DataBody::Bytes(bytes) => assert_eq!(bytes, &body),
            DataBody::File(path) => assert_eq!(std::fs::read(path).unwrap(), body),
        }
        a.engine.shutdown().await;
        b.engine.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_greeting_can_refuse_an_offline_send() {
    let (a, b) = paired().await;
    let peer = b.engine.id();
    b.engine.set_receivable(&["text"], false).unwrap();
    let known = &a.engine.peers()[0];
    assert!(!known.connected && known.receives.contains("text"));
    let id = a.engine.send_data(peer, "text", b"private").unwrap();
    a.until("refused", |t| t.id == id && t.phase == Phase::Failed)
        .await;
    assert!(a.engine.peers()[0].connected);
    assert!(!a.engine.peers()[0].receives.contains("text"));
    assert!(a.engine.send_data(peer, "text", b"next").is_err());
    assert!(b.engine.transfers().is_empty());
    a.engine.shutdown().await;
    b.engine.shutdown().await;
}

const BOOK: &str = "org.example.reader.book.v1";

async fn reader(home: &Path) -> Engine {
    start_with("Reader", home, &[BOOK]).await
}

async fn paired_reader() -> (Device, TempDir, Engine) {
    let laptop = Device::new("Laptop").await;
    let home = tempfile::tempdir().unwrap();
    let reader = reader(home.path()).await;
    let link = reader.start_pairing().await.unwrap();
    laptop.engine.pair(&link).await.unwrap();
    (laptop, home, reader)
}

fn take_book(reader: &Engine, home: &Path, bytes: &[u8]) -> String {
    let items = reader.pending_data();
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.capability, BOOK);
    assert_eq!(item.peer, reader.peers()[0].id);
    let DataBody::File(path) = &item.payload else {
        panic!("expected a streamed book");
    };
    assert!(path.starts_with(home.join("data")));
    assert!(std::fs::read(path).unwrap() == bytes);
    let state = std::fs::metadata(home.join("data/state.json")).unwrap();
    assert!(state.len() < bytes.len() as u64);
    assert_eq!(walk_size(reader.download_dir()), 0);
    reader.acknowledge_data(item.peer, BOOK, &item.id).unwrap();
    assert!(!path.exists());
    assert!(reader.pending_data().is_empty());
    item.id.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn small_inbox_bodies_stay_out_of_settings_and_survive_cleanup() {
    let (a, home, first) = paired_reader().await;
    let bytes = noise(256 * 1024);
    let meta = serde_json::json!({"title":"Notes"});
    a.engine
        .send_live_with_metadata(first.id(), BOOK, &bytes, meta.clone())
        .await
        .unwrap();
    let dir = home.path().join("data/inbox");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(std::fs::metadata(&file).unwrap().len(), bytes.len() as u64);
    first.set_name("Tablet");
    first.shutdown().await;
    assert!(
        std::fs::metadata(home.path().join("data/state.json"))
            .unwrap()
            .len()
            < 8192
    );
    let orphan = dir.join("a".repeat(64));
    std::fs::write(&orphan, b"unused").unwrap();
    let second = reader(home.path()).await;
    assert!(!orphan.exists());
    let item = second.next_data().await.unwrap();
    assert_eq!(item.metadata, meta);
    assert!(item.payload == DataBody::Bytes(bytes));
    second
        .acknowledge_data(a.engine.id(), BOOK, &item.id)
        .unwrap();
    assert!(!file.exists());
    a.engine.shutdown().await;
    second.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_stream_resumes_and_stays_until_acknowledged() {
    let (a, home, first) = paired_reader().await;
    let bytes = noise(64 * 1024 * 1024 + 19);
    let path = a.file("private.epub", &bytes);
    let metadata = serde_json::json!({"title":"Notes", "chapters":3});
    let id = a
        .engine
        .send_data_path_with_metadata(first.id(), BOOK, &path, metadata.clone())
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while a.engine.transfers()[0].bytes_done < 16 * 1024 * 1024 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
    first.shutdown().await;
    assert!(first.pending_data().is_empty());

    // The first active update after reconnect reports the retained offset.
    let mut events = a.engine.events();
    let second = reader(home.path()).await;
    second.probe();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Event::Transfer(t) = events.recv().await.unwrap()
                && t.id == id
                && t.phase == Phase::Active
            {
                assert!(t.bytes_done > 0 && t.bytes_done < t.bytes_total);
                break;
            }
        }
    })
    .await
    .unwrap();
    a.until("stream delivered", |t| t.id == id && t.phase == Phase::Done)
        .await;
    second.shutdown().await;
    let last = reader(home.path()).await;
    assert_eq!(last.pending_data()[0].metadata, metadata);
    assert_eq!(take_book(&last, home.path(), &bytes), id);
    assert!(path.exists(), "sending borrowed the source");
    last.shutdown().await;
    a.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_and_live_bytes_stream_to_a_reader_without_file_support() {
    let (mut a, home, first) = paired_reader().await;
    let peer = first.id();
    first.shutdown().await;
    let bytes = noise(5_000_000);
    let id = a.engine.send_data(peer, BOOK, &bytes).unwrap();
    let spool = a.engine.spool_dir().join(&id);
    assert_eq!(walk_size(&spool), bytes.len() as u64);
    let state = std::fs::metadata(a.home.path().join("data/state.json")).unwrap();
    assert!(state.len() < bytes.len() as u64);
    a.restart("Laptop").await;
    let second = reader(home.path()).await;
    a.engine
        .pair(&second.start_pairing().await.unwrap())
        .await
        .unwrap();
    a.until("stream delivered", |t| t.id == id && t.phase == Phase::Done)
        .await;
    assert_eq!(take_book(&second, home.path(), &bytes), id);
    a.engine.send_live(peer, BOOK, &bytes).await.unwrap();
    take_book(&second, home.path(), &bytes);
    assert!(!spool.exists());
    second.shutdown().await;
    a.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permanent_refusal_stops_only_that_delivery() {
    let (a, b) = paired().await;
    let peer = b.engine.id();
    let id = a.engine.send_data(peer, "text", &[0xff]).unwrap();
    a.until("invalid UTF-8 refused", |t| {
        t.id == id && t.phase == Phase::Failed
    })
    .await;
    assert!(a.engine.peers()[0].connected);
    assert!(b.engine.transfers().is_empty());
    a.engine.park();
    assert!(!selo_engine::queued_for_anyone(&a.home.path().join("data")));
    a.engine.send_data(peer, "text", b"next").unwrap();
    b.until("next message", |t| {
        t.text.as_deref() == Some("next") && t.phase == Phase::Done
    })
    .await;
    a.engine.shutdown().await;
    b.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offer_too_large_to_encode_is_not_retried() {
    let (a, b) = tokio::join!(Device::new("Laptop"), Device::new("Guest"));
    let (code, _) = b.engine.start_receiving().await.unwrap();
    // Guest text is JSON. Escaping brings an otherwise valid size over the frame limit.
    let text = "\0".repeat(1_500_000);
    let id = a.engine.send_once(&code, vec![], Some(text)).unwrap();
    let sent = a
        .until("large offer rejected", |t| t.id == id && t.phase.is_final())
        .await;
    assert_eq!(sent.phase, Phase::Failed);
    assert!(b.engine.transfers().is_empty());
    a.engine.shutdown().await;
    b.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_queue_still_delivers_files_and_text() {
    let (mut a, b) = paired().await;
    a.engine.shutdown().await;
    let peer = b.engine.id();
    let path = a.home.path().join("data/state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    // Queue entries from before the generic envelope had no data field.
    state["queue"] = serde_json::json!([
        {"id":"old-text", "peer":peer, "text":"a note"},
        {"id":"old-file", "peer":peer, "files":[{"path":a.file("one", b"first"), "name":"one"}]}
    ]);
    std::fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
    a.engine = start("Ana", a.home.path()).await;
    for id in ["old-text", "old-file"] {
        a.until("delivered", |t| t.id == id && t.phase == Phase::Done)
            .await;
    }
    assert_eq!(std::fs::read(b.received("one")).unwrap(), b"first");
    assert!(
        b.engine
            .transfers()
            .iter()
            .any(|t| t.text.as_deref() == Some("a note"))
    );
    assert!(b.engine.pending_data().is_empty());
    a.engine.shutdown().await;
    b.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_survives_a_sender_restart() {
    let (mut a, b) = paired().await;
    let ben = b.engine.id();
    let home = b.home;
    b.engine.shutdown().await;
    let path = a.file("note.txt", b"later");
    a.engine.send_paths(ben, &[path]).unwrap();
    assert!(a.engine.transfers()[0].phase != Phase::Done);
    a.restart("Ana").await;
    assert_eq!(a.engine.transfers().len(), 1);

    // Ports changed on both sides, so Ana's record of Ben is refreshed first.
    let b = Device {
        engine: start("Ben", home.path()).await,
        home,
    };
    let link = b.engine.start_pairing().await.unwrap();
    a.engine.pair(&link).await.unwrap();
    b.until("delivered", |t| t.phase == Phase::Done).await;
    assert_eq!(std::fs::read(b.received("note.txt")).unwrap(), b"later");
    a.until("confirmed", |t| t.phase == Phase::Done).await;
    a.restart("Ana").await;
    assert!(a.engine.transfers().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn borrowed_files_are_kept_when_parked() {
    let (mut a, b) = paired().await;
    let ben = b.engine.id();
    let home = b.home;
    b.engine.shutdown().await;
    let path = a.file("lent.txt", b"lent by another app");
    let file = std::fs::File::open(&path).unwrap();
    let source = selo_engine::Source::from_file(file, "lent.txt".into(), None).unwrap();
    a.engine.send(ben, vec![source]).unwrap();
    std::fs::remove_file(&path).unwrap();
    a.engine.park();
    a.restart("Ana").await;
    assert!(selo_engine::queued_for_anyone(&a.home.path().join("data")));

    let b = Device {
        engine: start("Ben", home.path()).await,
        home,
    };
    let link = b.engine.start_pairing().await.unwrap();
    a.engine.pair(&link).await.unwrap();
    b.until("delivered", |t| t.phase == Phase::Done).await;
    assert_eq!(
        std::fs::read(b.received("lent.txt")).unwrap(),
        b"lent by another app"
    );
    a.until("confirmed", |t| t.phase == Phase::Done).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        std::fs::read_dir(a.engine.spool_dir()).map_or(0, |d| d.count()),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn either_side_can_cancel() {
    for receiver_cancels in [false, true] {
        let (a, b) = paired().await;
        let path = a.file("big.bin", &noise(300_000_000));
        let id = a.engine.send_paths(b.engine.id(), &[path]).unwrap();
        let incoming = b.until("started", |t| t.bytes_done > 1_000_000).await;
        if receiver_cancels {
            b.engine.cancel(&incoming.id);
        } else {
            a.engine.cancel(&id);
        }
        a.until("sender stopped", |t| t.phase == Phase::Cancelled)
            .await;
        b.until("receiver stopped", |t| t.phase == Phase::Cancelled)
            .await;
        assert!(!b.received("big.bin").exists());
        assert_eq!(
            std::fs::read_dir(b.received(".selo-partial")).map_or(0, |d| d.count()),
            0
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_codes_work_once_and_strangers_are_refused() {
    let (a, b) = paired().await;
    let stranger = Device::new("Mallory").await;
    let link = a.engine.start_pairing().await.unwrap();
    a.engine.stop_pairing();
    assert!(stranger.engine.pair(&link).await.is_err());
    let link = a.engine.start_pairing().await.unwrap();
    b.engine.pair(&link).await.unwrap();
    assert!(
        stranger.engine.pair(&link).await.is_err(),
        "a code must not work twice"
    );
    assert_eq!(a.engine.peers().len(), 1);
    assert!(a.engine.pair(&link).await.is_err(), "own code");
    assert!(a.engine.pair("https://example.com").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn unpairing_reaches_the_other_side() {
    // Connected: both forget at once.
    let (a, b) = paired().await;
    a.engine.send_text(b.engine.id(), "hi".into()).unwrap();
    b.until("linked", |t| t.phase == Phase::Done).await;
    a.engine.unpair(b.engine.id()).await;
    assert!(a.engine.peers().is_empty());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !b.engine.peers().is_empty() {
        assert!(Instant::now() < deadline, "b still lists a");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Not connected: the sender learns when it tries.
    let (a, b) = paired().await;
    a.engine.unpair(b.engine.id()).await;
    b.engine
        .send_text(a.engine.id(), "still there?".into())
        .unwrap();
    let failed = b.until("refused", |t| t.phase == Phase::Failed).await;
    assert!(failed.error.as_ref().unwrap().contains("no longer paired"));
    assert!(a.engine.transfers().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_reaches_peers() {
    let (a, b) = paired().await;
    a.engine.send_text(b.engine.id(), "hi".into()).unwrap();
    b.until("linked", |t| t.phase == Phase::Done).await;
    let mut events = b.engine.events();
    a.engine.set_name("Ana's laptop");
    tokio::time::timeout(Duration::from_secs(5), async {
        while b.engine.peers()[0].name != "Ana's laptop" {
            let _: Result<Event, _> = events.recv().await;
        }
    })
    .await
    .unwrap();
}

#[test]
fn staged_files_survive_import_cleanup_and_container_relocation() {
    // End the first runtime like an app exit. Even a background task holding
    // a spool file open prevents moving the directory on Windows.
    let (original, receiver, remaining) = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (a, b) = paired().await;
        let ben = b.engine.id();
        b.engine.shutdown().await;
        let path = a.file("photo.jpg", b"imported");
        let ids = a
            .engine
            .send_staged_many(&[ben, ben], std::slice::from_ref(&path))
            .unwrap();
        std::fs::remove_file(path).unwrap();
        a.engine.cancel(&ids[0]);
        a.until("cancelled", |t| t.phase == Phase::Cancelled).await;
        a.engine.shutdown().await;
        (a.home, b.home, ids[1].clone())
    });

    let moved = tempfile::tempdir().unwrap();
    std::fs::rename(original.path().join("data"), moved.path().join("data")).unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let a = Device {
            engine: start("Ana", moved.path()).await,
            home: moved,
        };
        let b = start("Ben", receiver.path()).await;
        a.engine
            .pair(&b.start_pairing().await.unwrap())
            .await
            .unwrap();
        a.until("sent", |t| t.id == remaining && t.phase == Phase::Done)
            .await;
        assert_eq!(
            std::fs::read(b.download_dir().join("photo.jpg")).unwrap(),
            b"imported"
        );
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn one_code_accepts_only_one_transfer_and_never_pairs() {
    let (a, b, c) = tokio::join!(Device::new("Ana"), Device::new("Ben"), Device::new("Chen"));
    let (link, receive) = b.engine.start_receiving().await.unwrap();
    assert!(a.engine.pair(&link).await.is_err());
    assert!(
        b.engine
            .send_once(&link, vec![], Some("self".into()))
            .is_err()
    );
    let first = a
        .engine
        .send_once(&link, vec![], Some("hello".into()))
        .unwrap();
    let got = b
        .until("one-time text", |t| {
            t.id == receive && t.phase == Phase::Done
        })
        .await;
    assert_eq!(got.text.as_deref(), Some("hello"));
    a.until("sent", |t| t.id == first && t.phase == Phase::Done)
        .await;
    for sender in [&a, &c] {
        let replay = sender
            .engine
            .send_once(&link, vec![], Some("again".into()))
            .unwrap();
        sender
            .until("rejected reuse", |t| {
                t.id == replay && t.phase == Phase::Failed
            })
            .await;
    }
    let (old, old_id) = b.engine.start_receiving().await.unwrap();
    let (new, new_id) = b.engine.start_receiving().await.unwrap();
    b.engine.stop_receiving(&old_id);
    let revoked = a
        .engine
        .send_once(&old, vec![], Some("old".into()))
        .unwrap();
    a.until("replaced", |t| t.id == revoked && t.phase == Phase::Failed)
        .await;
    let data = noise(1234567);
    c.engine
        .send_paths_once(&new, &[c.file("hello.bin", &data)])
        .unwrap();
    b.until("one-time file", |t| {
        t.id == new_id && t.phase == Phase::Done
    })
    .await;
    assert_eq!(std::fs::read(b.received("hello.bin")).unwrap(), data);
    assert_eq!(b.engine.transfers().len(), 2);
    for d in [&a, &b, &c] {
        assert!(d.engine.peers().is_empty());
        assert!(d.engine.mesh_id().is_none());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_transfer_works_with_the_saved_relay_offline() {
    let home = tempfile::tempdir().unwrap();
    let start = || {
        Engine::start(Config {
            data_dir: home.path().join("data"),
            download_dir: home.path().join("in"),
            default_name: "Phone".into(),
            kind: DeviceKind::Phone,
            receives: ["file", "text"].map(Into::into).into(),
            mark: None,
            network: Network::Internet { relays: Vec::new() },
            resident: false,
        })
    };
    let phone = start().await.unwrap();
    assert_eq!(phone.relay_url(), "");
    phone.set_relay_url("https://127.0.0.1:1").await.unwrap();
    assert!(phone.set_relay_url("not a relay").await.is_err());
    phone.shutdown().await;
    let phone = start().await.unwrap();
    assert_eq!(phone.relay_url(), "https://127.0.0.1:1/");
    let mut events = phone.events();
    let laptop = Device::new("Laptop").await;
    let link = laptop.engine.start_pairing().await.unwrap();
    let peer = phone.pair(&link).await.unwrap();
    let path = home.path().join("direct.txt");
    std::fs::write(&path, "Direct").unwrap();
    let id = phone.send_paths(peer.id, &[path]).unwrap();
    let got = laptop
        .until("direct file", |t| t.phase == Phase::Done)
        .await;
    assert!(got.direct);
    assert_eq!(
        std::fs::read_to_string(laptop.received("direct.txt")).unwrap(),
        "Direct"
    );
    assert!(phone.transfers().iter().any(|t| t.id == id));
    tokio::time::timeout(Duration::from_secs(12), async {
        while !matches!(events.recv().await.unwrap(), Event::RelayWarning(_)) {}
    })
    .await
    .unwrap();
    assert!(phone.relay_warning().unwrap().contains("relay"));
    phone.set_relay_url("").await.unwrap();
    assert!(phone.relay_url().is_empty());
    assert!(phone.relay_warning().is_none());
    phone.shutdown().await;
    laptop.engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_does_not_send_edits_made_after_queueing() {
    let (a, mut b) = paired().await;
    b.engine.shutdown().await;
    let path = a.file("report.txt", b"approved");
    let id = a.engine.send_paths(b.engine.id(), &[path]).unwrap();
    a.file("report.txt", b"approved plus private notes");

    b.engine = start("Ben", b.home.path()).await;
    b.engine.probe();
    let sent = a
        .until("send result", |t| t.id == id && t.phase.is_final())
        .await;
    assert_eq!(sent.phase, Phase::Failed);
    assert!(sent.error.as_ref().unwrap().contains("changed"));
    assert!(!b.received("report.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_does_not_send_replacement_files() {
    let (mut a, b) = paired().await;
    b.engine.shutdown().await;
    let path = a.file("report", b"selected");
    a.engine
        .send_paths(b.engine.id(), std::slice::from_ref(&path))
        .unwrap();
    std::fs::rename(&path, path.with_extension("old")).unwrap();
    a.file("report", b"different contents");
    a.restart("Ana").await;
    let item = a.engine.transfers().pop().unwrap();
    assert_eq!(item.phase, Phase::Failed);
    assert!(item.error.as_ref().unwrap().contains("changed"));
}

#[tokio::test(flavor = "multi_thread")]
async fn parking_rejects_edited_borrowed_files() {
    let (mut a, b) = paired().await;
    b.engine.shutdown().await;
    let path = a.file("lent.txt", b"approved");
    let file = std::fs::File::open(path).unwrap();
    let source = selo_engine::Source::from_file(file, "lent.txt".into(), None).unwrap();
    let id = a.engine.send(b.engine.id(), vec![source]).unwrap();
    a.file("lent.txt", b"edited in another app");
    a.engine.park();
    a.restart("Ana").await;
    let failed = a.engine.transfers().pop().unwrap();
    assert_eq!(failed.id, id);
    assert_eq!(failed.phase, Phase::Failed);
    assert!(failed.error.as_ref().unwrap().contains("changed"));
    assert!(!selo_engine::queued_for_anyone(&a.home.path().join("data")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_borrowed_file_is_not_copied_for_a_reachable_device() {
    let (a, b) = paired().await;
    let bytes = noise(20_000_000);
    let file = std::fs::File::open(a.file("video.mp4", &bytes)).unwrap();
    let source = selo_engine::Source::from_file(file, "video.mp4".into(), None).unwrap();
    let id = a.engine.send(b.engine.id(), vec![source]).unwrap();
    let start = tokio::time::Instant::now();
    loop {
        assert!(!a.engine.spool_dir().exists(), "copied the original");
        let sent = a.engine.transfers().pop().unwrap();
        if sent.id == id && sent.phase == Phase::Done {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(std::fs::read(b.received("video.mp4")).unwrap(), bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_recipients_share_one_copy_of_a_borrowed_file() {
    let (mut a, mut b) = paired().await;
    let ben = b.engine.id();
    b.engine.shutdown().await;
    let bytes = noise(3_000_000);
    let path = a.file("photo.jpg", &bytes);
    let source = selo_engine::Source::from_file(
        std::fs::File::open(&path).unwrap(),
        "photo.jpg".into(),
        None,
    )
    .unwrap();
    let ids = a.engine.send_many(&[ben, ben], vec![source]).unwrap();
    let spool = a.engine.spool_dir();
    assert!(!spool.exists(), "copied before shutting down");
    a.engine.park();
    assert_eq!(walk_size(&spool), bytes.len() as u64);
    std::fs::remove_file(&path).unwrap();

    a.restart("Ana").await;
    assert_eq!(walk_size(&spool), bytes.len() as u64);
    // The copy has to outlast the first recipient to finish.
    a.engine.cancel(&ids[0]);
    a.until("cancelled", |t| {
        t.id == ids[0] && t.phase == Phase::Cancelled
    })
    .await;
    b.engine = start("Ben", b.home.path()).await;
    // Ports changed on both sides.
    let link = b.engine.start_pairing().await.unwrap();
    a.engine.pair(&link).await.unwrap();
    a.until("delivered", |t| t.id == ids[1] && t.phase == Phase::Done)
        .await;
    assert_eq!(std::fs::read(b.received("photo.jpg")).unwrap(), bytes);
    tokio::time::timeout(Duration::from_secs(5), async {
        while walk_size(&spool) > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the copy is removed after the last recipient");
}

#[tokio::test(flavor = "multi_thread")]
async fn mixed_sources_keep_the_original_version_and_failure_until_cleared() {
    let (mut a, b) = paired().await;
    b.engine.shutdown().await;
    let path = a.file("report", b"selected");
    let report = selo_engine::Source::open(&path, "report".into()).unwrap();
    let file = std::fs::File::open(a.file("lent", b"copy")).unwrap();
    let lent = selo_engine::Source::from_file(file, "lent".into(), None).unwrap();
    let id = a.engine.send(b.engine.id(), vec![report, lent]).unwrap();
    a.file("report", b"private edits");
    a.engine.park();
    let spool = a.engine.spool_dir().join(&id);
    assert!(spool.exists());
    a.restart("Ana").await;
    assert!(!spool.exists());
    assert!(!selo_engine::queued_for_anyone(&a.home.path().join("data")));
    a.engine.set_name("Laptop");
    a.restart("Ana").await;
    let failed = a.engine.transfers().pop().unwrap();
    assert_eq!(failed.id, id);
    assert_eq!(failed.names, ["report", "lent"]);
    assert_eq!(failed.phase, Phase::Failed);
    assert!(failed.error.as_ref().unwrap().contains("changed"));
    a.engine.clear_finished();
    a.restart("Ana").await;
    assert!(a.engine.transfers().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn startup_cleans_orphaned_spool_files_while_keeping_queued_ones() {
    let (mut a, b) = paired().await;
    b.engine.shutdown().await;
    let file = std::fs::File::open(a.file("clip.mp4", b"queued-bytes")).unwrap();
    let lent = selo_engine::Source::from_file(file, "clip.mp4".into(), None).unwrap();
    let id = a.engine.send(b.engine.id(), vec![lent]).unwrap();
    a.engine.park();

    let spool = a.engine.spool_dir();
    let live = spool.join(&id);
    assert!(live.exists());
    let crashed = spool.join("crashed-job");
    let streams = spool.join("streams");
    let stray = spool.join("stray");
    std::fs::create_dir_all(&crashed).unwrap();
    std::fs::create_dir_all(&streams).unwrap();
    std::fs::write(crashed.join("half.bin"), b"partial").unwrap();
    std::fs::write(streams.join("0-pipe"), b"pipe").unwrap();
    std::fs::write(&stray, b"junk").unwrap();

    a.restart("Ana").await;
    assert!(!crashed.exists(), "orphan job copy was kept");
    assert!(!streams.exists(), "orphan pipe stream was kept");
    assert!(!stray.exists(), "stray file in spool was kept");
    assert!(live.exists(), "live queued copy was removed");

    // A peer removed from state while stopped also drops its spooled copy.
    a.engine.shutdown().await;
    let state_path = a.home.path().join("data/state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    state["peers"] = serde_json::json!([]);
    std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
    a.engine = start("Ana", a.home.path()).await;
    assert!(!spool.exists(), "unpaired peer copy was kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_spooled_copy_is_removed_after_seven_days() {
    let (mut a, mut b) = paired().await;
    let ben = b.engine.id();
    b.engine.shutdown().await;

    let lent_file = std::fs::File::open(a.file("video.mp4", b"spooled")).unwrap();
    let lent = selo_engine::Source::from_file(lent_file, "video.mp4".into(), None).unwrap();
    let spooled_id = a.engine.send(ben, vec![lent]).unwrap();

    let kept_path = a.file("notes.txt", b"original-on-disk");
    let kept_id = a.engine.send_paths(ben, &[kept_path]).unwrap();

    a.engine.park();
    let spool = a.engine.spool_dir();
    assert!(spool.join(&spooled_id).exists());
    a.engine.shutdown().await;

    let state_path = a.home.path().join("data/state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    let eight_days_ms = 8 * 24 * 3600 * 1000u64;
    let queue = state["queue"].as_array_mut().unwrap();
    for entry in queue.iter_mut() {
        if entry["id"] == spooled_id {
            let at = entry["spooled_ms"].as_u64().expect("spooled_ms recorded");
            entry["spooled_ms"] = serde_json::json!(at.saturating_sub(eight_days_ms));
        } else if entry["id"] == kept_id {
            assert!(
                entry.get("spooled_ms").is_none(),
                "non-spooled file should not have spooled_ms"
            );
        }
    }
    std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    a.engine = start("Ana", a.home.path()).await;
    assert!(!spool.exists(), "expired spool copy was not deleted");
    let failed = a
        .engine
        .transfers()
        .into_iter()
        .find(|t| t.id == spooled_id)
        .expect("expired transfer reported as failed");
    assert_eq!(failed.phase, Phase::Failed);
    assert!(failed.error.as_deref().unwrap_or("").contains("7 days"));

    // A non-spooled transfer stays queued and delivers when the device returns.
    b.engine = start("Ben", b.home.path()).await;
    let link = b.engine.start_pairing().await.unwrap();
    a.engine.pair(&link).await.unwrap();
    a.until("delivered", |t| t.id == kept_id && t.phase == Phase::Done)
        .await;
    assert_eq!(
        std::fs::read(b.received("notes.txt")).unwrap(),
        b"original-on-disk"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_typed_data_records_failure_and_removes_copy() {
    let (mut a, b) = tokio::join!(Device::new("Ana"), Device::new("Ben"));
    b.engine.set_receivable(&["custom"], true).unwrap();
    let ben = a
        .engine
        .pair(&b.engine.start_pairing().await.unwrap())
        .await
        .unwrap()
        .id;
    b.engine.shutdown().await;

    let data_id = a.engine.send_data(ben, "custom", b"payload").unwrap();
    let spool = a.engine.spool_dir();
    assert!(spool.join(&data_id).exists());
    a.engine.shutdown().await;

    let state_path = a.home.path().join("data/state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    let eight_days_ms = 8 * 24 * 3600 * 1000u64;
    for entry in state["queue"].as_array_mut().unwrap().iter_mut() {
        if entry["id"] == data_id {
            let at = entry["spooled_ms"].as_u64().expect("spooled_ms recorded");
            entry["spooled_ms"] = serde_json::json!(at.saturating_sub(eight_days_ms));
        }
    }
    std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    a.engine = start("Ana", a.home.path()).await;
    assert!(!spool.exists(), "expired data copy was not deleted");
    let failed = a
        .engine
        .transfers()
        .into_iter()
        .find(|t| t.id == data_id)
        .expect("expired typed-data transfer reported as failed");
    assert_eq!(failed.phase, Phase::Failed);
    assert_eq!(failed.names, ["custom"]);
    assert!(failed.error.as_deref().unwrap_or("").contains("7 days"));
}
