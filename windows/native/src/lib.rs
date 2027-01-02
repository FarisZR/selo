//! One resident engine per desktop process. The UI posts commands and a single
//! background thread delivers replies and engine events, in order, without polling.
use std::{
    ffi::{CStr, c_char},
    path::PathBuf,
    sync::OnceLock,
};

use anyhow::{Result, ensure};
use qrcode::{Color, QrCode};
use selo_engine::{
    Config, DeviceKind, Direction, EndpointId, Engine, Event, Features, Media, MediaAction,
    Network, NotificationAction, Phase, Transfer, content, read_clipboard_image,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast::error::RecvError, mpsc};

type Emit = extern "C" fn(i32, *const u8, usize);
static COMMANDS: OnceLock<mpsc::UnboundedSender<(i32, Vec<u8>)>> = OnceLock::new();
static STOP: Notify = Notify::const_new();

#[derive(Deserialize)]
struct Options {
    data: PathBuf,
    downloads: PathBuf,
    name: String,
    kind: DeviceKind,
    local: bool,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Command {
    CanRestart,
    Battery {
        battery: Option<selo_engine::Battery>,
    },
    Media {
        media: Option<Media>,
    },
    ControlMedia {
        peer: EndpointId,
        #[serde(flatten)]
        action: MediaAction,
    },
    Probe,
    Resume,
    Name {
        name: String,
    },
    Relay {
        url: String,
    },
    Features {
        peer: Option<EndpointId>,
        features: Features,
    },
    Apps {
        peer: EndpointId,
    },
    App {
        peer: EndpointId,
        app: Option<String>,
        enabled: bool,
    },
    Dismiss {
        peer: EndpointId,
        id: String,
    },
    Act {
        peer: EndpointId,
        action: NotificationAction,
    },
    Clipboard {
        text: String,
        peer: Option<EndpointId>,
        manual: bool,
    },
    ClipboardImage {
        path: PathBuf,
        peer: Option<EndpointId>,
        manual: bool,
    },
    PairCode,
    StopPairing,
    Pair {
        link: String,
    },
    Unpair {
        peer: EndpointId,
    },
    Leave {
        anyway: bool,
    },
    Ring {
        peer: EndpointId,
        on: bool,
    },
    Receive,
    StopReceiving {
        id: String,
    },
    Send {
        peers: Vec<EndpointId>,
        link: Option<String>,
        paths: Vec<PathBuf>,
        text: Option<String>,
    },
    Cancel {
        id: String,
    },
    Clear,
}

fn code(link: &str, id: Option<&str>) -> Result<Value> {
    let qr = QrCode::new(link).map_err(|_| anyhow::anyhow!("Could not make a QR code"))?;
    let modules: String = qr
        .to_colors()
        .iter()
        .map(|c| if *c == Color::Dark { '1' } else { '0' })
        .collect();
    Ok(json!({"link":link, "id":id, "width":qr.width(), "modules":modules}))
}

async fn command(engine: &Engine, body: &[u8]) -> Result<Value> {
    use Command::*;
    match serde_json::from_slice(body)? {
        CanRestart => {
            // A transfer can start before its event reaches the desktop.
            let busy = engine.is_pending()
                || engine
                    .transfers()
                    .iter()
                    .any(|t| matches!(t.phase, Phase::Connecting | Phase::Active));
            return Ok(json!(!busy));
        }
        Battery { battery } => engine.set_battery(battery),
        Media { media } => engine.set_media(media),
        ControlMedia { peer, action } => engine.control_media(peer, action).await?,
        Probe => {
            engine.sync();
            engine.probe();
        }
        Resume => {
            engine.network_changed().await;
            engine.announce_ready();
        }
        Name { name } => {
            engine.set_name(&name);
            return Ok(json!(engine.name()));
        }
        Relay { url } => {
            engine.set_relay_url(&url).await?;
            return Ok(json!(engine.relay_url()));
        }
        Features {
            peer: Some(peer),
            features,
        } => engine.set_peer_features(peer, features)?,
        Features {
            peer: None,
            features,
        } => engine.set_features(features),
        Apps { peer } => return Ok(json!(engine.notification_apps(peer)?)),
        App { peer, app, enabled } => engine.set_notification_app(peer, app.as_deref(), enabled)?,
        Dismiss { peer, id } => engine.dismiss_notification(peer, id),
        Act { peer, action } => engine.act_on_notification(peer, action).await?,
        Clipboard { text, peer, manual } => {
            let targets = peer.map(|p| vec![p]);
            if manual {
                let count = engine.send_clipboard_now(text, targets, true).await?;
                ensure!(count > 0, "No device received the clipboard");
                return Ok(json!(count));
            }
            engine.set_clipboard(text, None, false)?;
        }
        ClipboardImage { path, peer, manual } => {
            let targets = peer.map(|p| vec![p]);
            let image = read_clipboard_image(&path)?;
            let count = engine
                .send_clipboard_image_now(image, targets, manual)
                .await?;
            ensure!(!manual || count > 0, "No device received the clipboard");
            return Ok(json!(count));
        }
        PairCode => {
            let result = code(&engine.start_pairing().await?, None);
            if result.is_err() {
                engine.stop_pairing();
            }
            return result;
        }
        StopPairing => engine.stop_pairing(),
        Pair { link } => {
            engine.pair(&link).await?;
        }
        Unpair { peer } => engine.unpair(peer).await,
        Leave { anyway } => return Ok(json!(engine.leave(anyway).await?)),
        Ring { peer, on } => engine.ring(peer, on)?,
        Receive => {
            let (link, id) = engine.start_receiving().await?;
            let result = code(&link, Some(&id));
            if result.is_err() {
                engine.stop_receiving(&id);
            }
            return result;
        }
        StopReceiving { id } => engine.stop_receiving(&id),
        Send {
            peers,
            link,
            paths,
            text,
        } => {
            ensure!(
                paths.is_empty() == text.is_some(),
                "Choose files or enter text"
            );
            ensure!(text.as_deref() != Some(""), "Enter text to send");
            ensure!(
                link.is_some() == peers.is_empty(),
                "Choose a device or a one-time link"
            );
            let ids = match (link, text) {
                (Some(link), Some(text)) => vec![engine.send_once(&link, vec![], Some(text))?],
                (Some(link), None) => vec![engine.send_paths_once(&link, &paths)?],
                (None, Some(text)) => engine.send_text_many(&peers, text)?,
                (None, None) => engine.send_paths_many(&peers, &paths)?,
            };
            return Ok(json!(ids));
        }
        Cancel { id } => engine.cancel(&id),
        Clear => engine.clear_finished(),
    }
    Ok(Value::Null)
}

fn transfer(t: &Transfer) -> Value {
    let phase = match t.phase {
        Phase::Connecting => "connecting",
        Phase::Waiting => "waiting",
        Phase::Active => "active",
        Phase::Done => "done",
        Phase::Failed => "failed",
        Phase::Cancelled => "cancelled",
    };
    json!({
        "id":t.id, "peer":t.peer, "name":t.peer_name, "incoming":t.direction == Direction::Receive,
        "phase":phase, "names":t.names, "count":t.file_count, "text":t.text,
        "bytesPerSecond":t.bytes_per_second, "secondsRemaining":t.seconds_remaining,
        "done":t.bytes_done, "total":t.bytes_total, "direct":t.direct,
        "saved":t.saved, "error":t.error, "link":t.link(),
    })
}

fn peers(engine: &Engine) -> Value {
    Value::Array(engine.peers().iter().map(|p| json!({
        "id":p.id, "name":p.name, "kind":p.kind, "connected":p.connected, "lastSeenMs":p.last_seen_ms, "share":p.share,
        "receives":p.receives, "battery":p.battery, "media":p.media,
        "ring":p.ring.as_ref().map(|r| json!({"on":r.on, "failed":r.failed, "note":r.note})),
    })).collect())
}

fn snapshot(engine: &Engine) -> Value {
    json!({"event":"state", "name":engine.name(), "relay":engine.relay_url(),
        "features":engine.features(), "peers":peers(engine), "mediaWanted":engine.media_wanted(),
        "transfers":engine.transfers().iter().map(|t| transfer(t)).collect::<Vec<_>>()})
}

fn event(engine: &Engine, message: Event) -> Option<Value> {
    Some(match message {
        Event::WakeKeyChanged => return None, // Windows has no push subscription.
        // This computer's own notifications are not shared.
        Event::NotificationAction(_) => return None,
        Event::Ring(_) => return None, // Computers only ask others to ring.
        Event::PeersChanged => {
            json!({"event":"peers", "peers":peers(engine), "mediaWanted":engine.media_wanted()})
        }
        Event::MediaControl { control, .. } => json!({"event":"mediaControl", "control":control}),
        Event::Paired(p) => json!({"event":"paired", "name":p.name}),
        Event::FeaturesChanged(f) => json!({"event":"features", "features":f}),
        Event::RelayWarning(message) => json!({"event":"warning", "message":message}),
        Event::Transfer(t) => json!({"event":"transfer", "transfer":transfer(&t)}),
        Event::Clipboard(c) => json!({"event":"clipboard", "peer":c.peer, "text":c.item.text}),
        Event::ClipboardImage(c) => {
            json!({"event":"clipboardImage", "peer":c.peer, "path":c.path, "mime":c.mime})
        }
        Event::Notification(n) => {
            json!({"event":"notification", "peer":n.peer, "name":n.peer_name, "item":n.notification})
        }
        Event::NotificationDismissed { peer, id } => {
            json!({"event":"dismissed", "peer":peer, "id":id})
        }
        Event::Call(c) => json!({"event":"call", "peer":c.peer, "name":c.peer_name, "item":c.call}),
    })
}

fn emit(callback: Emit, id: i32, value: Value) {
    let bytes = value.to_string();
    callback(id, bytes.as_ptr(), bytes.len());
}

async fn run(options: Options, callback: Emit) -> Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    ensure!(COMMANDS.set(tx).is_ok(), "Selo is already running");
    let engine = Engine::start(Config {
        data_dir: options.data,
        download_dir: options.downloads,
        default_name: options.name,
        kind: options.kind,
        receives: [
            content::FILE,
            content::TEXT,
            content::CLIPBOARD,
            content::NOTIFICATION,
            content::NOTIFICATION_DISMISS,
            content::CALL,
            content::BATTERY,
            content::CLIPBOARD_IMAGE,
            content::RINGING,
            content::MEDIA,
            content::MEDIA_CONTROL,
        ]
        .into_iter()
        .map(Into::into)
        .collect(),
        mark: None,
        resident: true,
        network: if options.local {
            Network::Local
        } else {
            Network::Internet { relays: vec![] }
        },
    })
    .await?;
    let mut events = engine.events();
    emit(callback, 0, snapshot(&engine));
    engine.announce_ready();
    engine.sync();
    // Keep forwarding events even while waiting for another device to pair.
    let commands = async {
        while let Some((id, bytes)) = rx.recv().await {
            // Waking another device can take a minute. Nothing else waits for that.
            let slow = matches!(
                serde_json::from_slice(&bytes),
                Ok(Command::Act { .. }
                    | Command::ClipboardImage { .. }
                    | Command::ControlMedia { .. }
                    | Command::Leave { .. })
            );
            let engine = engine.clone();
            let work = async move {
                let result = match command(&engine, &bytes).await {
                    Ok(value) => json!({"value":value}),
                    Err(e) => json!({"error":format!("{e:#}")}),
                };
                emit(callback, id, result);
            };
            if slow {
                tokio::spawn(work);
            } else {
                work.await;
            }
        }
    };
    let forward = async {
        loop {
            let update = match events.recv().await {
                Ok(message) => event(&engine, message),
                Err(RecvError::Lagged(_)) => Some(snapshot(&engine)),
                Err(RecvError::Closed) => break,
            };
            if let Some(value) = update {
                emit(callback, 0, value);
            }
        }
    };
    tokio::select! {
        _ = STOP.notified() => (),
        _ = commands => (),
        _ = forward => (),
    }
    engine.park();
    engine.shutdown().await;
    Ok(())
}

/// # Safety
/// The caller owns the NUL-terminated JSON and keeps the callback alive until
/// this returns. Callback data is borrowed for the duration of the call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn selo_run(options: *const c_char, callback: Emit) {
    let bytes = unsafe { CStr::from_ptr(options) }.to_bytes();
    let start = || -> Result<()> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?
            .block_on(run(serde_json::from_slice(bytes)?, callback))
    };
    if let Err(e) = start() {
        emit(
            callback,
            0,
            json!({"event":"fatal", "message":format!("{e:#}")}),
        );
    }
}

/// # Safety
/// The caller supplies NUL-terminated UTF-8 JSON, or null to stop.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn selo_post(id: i32, body: *const c_char) -> bool {
    if body.is_null() {
        STOP.notify_one();
        return true;
    }
    let bytes = unsafe { CStr::from_ptr(body) }.to_bytes().to_vec();
    COMMANDS
        .get()
        .is_some_and(|tx| tx.send((id, bytes)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use selo_engine::{CallAlert, CallPhase, NotificationButton, RemoteNotification, content};
    use std::time::Duration;
    use tokio::sync::broadcast::Receiver;

    async fn device(home: &tempfile::TempDir, name: &str) -> Engine {
        Engine::start(Config {
            data_dir: home.path().join(name),
            download_dir: home.path().join(format!("{name}-downloads")),
            default_name: name.into(),
            kind: if name == "PC" {
                DeviceKind::Desktop
            } else {
                DeviceKind::Phone
            },
            mark: None,
            resident: true,
            receives: [
                "file",
                "text",
                "clipboard",
                "notification",
                "call",
                "notification_dismiss",
                "ringing",
            ]
            .map(Into::into)
            .into(),
            network: Network::Local,
        })
        .await
        .unwrap()
    }

    async fn next(engine: &Engine, events: &mut Receiver<Event>, kind: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(value) = event(engine, events.recv().await.unwrap())
                    && value["event"] == kind
                {
                    break value;
                }
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn mirrors_phone_updates_and_controls_apps() {
        let home = tempfile::tempdir().unwrap();
        let pc = device(&home, "PC").await;
        let phone = device(&home, "Phone").await;
        let mut events = pc.events();
        let mut replies = phone.events();
        phone
            .set_receivable(&[content::NOTIFICATION_ACTION], true)
            .unwrap();
        phone
            .pair(&pc.start_pairing().await.unwrap())
            .await
            .unwrap();
        let peer = phone.id();
        assert_eq!(next(&pc, &mut events, "paired").await["name"], "Phone");

        phone.push_notification(RemoteNotification {
            id: "chat-1".into(),
            dismiss_id: Some("message-1".into()),
            app_id: "org.chat".into(),
            app: "Chat".into(),
            title: "Alex".into(),
            text: "Hello".into(),
            timestamp_ms: 10,
            buttons: vec![NotificationButton {
                id: "0".into(),
                title: "Reply".into(),
                reply: true,
            }],
        });
        let notice = next(&pc, &mut events, "notification").await;
        assert_eq!(notice["peer"], peer.to_string());
        assert_eq!(notice["item"]["app_id"], "org.chat");
        let request = async |value: Value| {
            command(&pc, &serde_json::to_vec(&value).unwrap())
                .await
                .unwrap()
        };
        assert_eq!(
            notice["item"]["buttons"],
            json!([{"id":"0", "title":"Reply", "reply":true}])
        );
        let action = json!({"id":"1", "notification":"message-1", "button":"0", "text":"Hi"});
        let answer = async {
            loop {
                if let Event::NotificationAction(e) = replies.recv().await.unwrap() {
                    e.finish(Ok(()));
                    break e.action.text;
                }
            }
        };
        let (_, sent) = tokio::join!(
            request(json!({"op":"act", "peer":peer, "action":action})),
            answer
        );
        assert_eq!(sent.as_deref(), Some("Hi"));
        request(json!({"op":"dismiss", "peer":peer, "id":notice["item"]["dismiss_id"]})).await;
        assert_eq!(
            next(&phone, &mut replies, "dismissed").await["id"],
            "message-1"
        );

        request(json!({"op":"app", "peer":peer, "enabled":false})).await;
        let apps = request(json!({"op":"apps", "peer":peer})).await;
        assert_eq!(apps["block_new"], true);
        assert_eq!(apps["apps"]["org.chat"], json!(["Chat", false]));
        request(json!({"op":"app", "peer":peer, "app":"org.chat", "enabled":true})).await;
        assert!(pc.notification_apps(peer).unwrap().apps["org.chat"].1);

        for phase in [CallPhase::Ringing, CallPhase::Talking, CallPhase::Ended] {
            phone.push_call(CallAlert {
                id: "1".into(),
                caller: "Sam".into(),
                app: "Phone".into(),
                phase,
                timestamp_ms: 11,
            });
            let call = next(&pc, &mut events, "call").await;
            assert_eq!(call["item"]["phase"], json!(phase));
            assert_eq!(call["item"]["caller"], "Sam");
        }

        phone.set_receivable(&[content::RING], true).unwrap();
        while !pc.peers()[0].receives.contains("ring") {
            next(&pc, &mut events, "peers").await;
        }
        request(json!({"op":"ring", "peer":peer, "on":true})).await;
        let ring = loop {
            if let Event::Ring(ring) = replies.recv().await.unwrap() {
                break ring;
            }
        };
        phone.report_ring(ring.peer, ring.id, true, None);
        let ringing = json!({"on":true, "failed":false, "note":"Ringing"});
        while peers(&pc)[0]["ring"] != ringing {
            next(&pc, &mut events, "peers").await;
        }
        phone.shutdown().await;
        pc.shutdown().await;
    }

    #[tokio::test]
    async fn guest_links_are_separate_and_cannot_mix_targets() {
        let home = tempfile::tempdir().unwrap();
        let pc = device(&home, "PC").await;
        let phone = device(&home, "Phone").await;
        let code = command(&pc, br#"{"op":"receive"}"#).await.unwrap();
        let link = code["link"].as_str().unwrap();
        assert!(phone.pair(link).await.is_err());
        let both = json!({"op":"send", "peers":[pc.id()], "link":link, "paths":[], "text":"hi"});
        assert!(
            command(&phone, &serde_json::to_vec(&both).unwrap())
                .await
                .is_err()
        );
        assert!(phone.transfers().is_empty());
        let stop = json!({"op":"stopReceiving", "id":code["id"]});
        command(&pc, &serde_json::to_vec(&stop).unwrap())
            .await
            .unwrap();
        let mut events = phone.events();
        phone
            .send_once(link, Vec::new(), Some("hi".into()))
            .unwrap();
        loop {
            let t = next(&phone, &mut events, "transfer").await;
            if t["transfer"]["phase"] == "failed" {
                break;
            }
        }
        assert!(pc.peers().is_empty() && pc.transfers().is_empty());
        phone.shutdown().await;
        pc.shutdown().await;
    }
}
