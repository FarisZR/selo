use std::{collections::HashSet, sync::Arc};

use anyhow::{Context, Result};
use futures_util::StreamExt;
use selo_engine::{ClipboardImageEvent, Config, Engine, Event, Network, Phase, content};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::{
        Mutex,
        broadcast::{self, error::RecvError},
    },
};
use tracing::{info, warn};
use zbus::{Connection, fdo::DBusProxy, names::BusName, object_server::InterfaceRef, proxy};

use crate::{
    audio::CallMuter,
    battery,
    bus::{self, Service},
    clipboard::{self, Clipboard},
    media,
    notify::{Notifier, Replies},
    system,
};

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login {
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

pub async fn run() -> Result<()> {
    let relays = match std::env::var("SELO_RELAY") {
        Ok(url) if !url.is_empty() => vec![url.parse().context("SELO_RELAY is not a URL")?],
        _ => Vec::new(),
    };
    let bus = bus::session_builder().build().await?;
    let mut receives = vec![
        content::FILE,
        content::TEXT,
        content::CLIPBOARD,
        content::RINGING,
    ];
    let desktop = system::has_desktop() || shows_notifications(&bus).await.unwrap_or(true);
    if desktop {
        receives.extend(ON_SCREEN);
    }
    if system::takes_images().exists() {
        receives.push(content::CLIPBOARD_IMAGE);
    }
    let engine = Engine::start(Config {
        data_dir: system::data_dir(),
        download_dir: system::download_dir(),
        default_name: system::device_name(),
        kind: system::device_kind(),
        receives: receives.into_iter().map(Into::into).collect(),
        mark: None,
        network: Network::Internet { relays },
        resident: true,
    })
    .await?;
    let events = engine.events();
    tokio::spawn({
        let (engine, bus) = (engine.clone(), bus.clone());
        async move {
            if !desktop {
                if let Err(e) = until_desktop(&bus).await {
                    return warn!("a desktop will not be noticed: {e}");
                }
                if let Err(e) = engine.set_receivable(&ON_SCREEN, true) {
                    return warn!("could not enable desktop features: {e}");
                }
            }
            // Only now, because a server has no reason to run UPower.
            let battery = async {
                if let Err(e) = battery::watch(&engine).await {
                    info!("the battery is not shown on other devices: {e}");
                }
                engine.set_battery(None);
            };
            let (busy, plays_here) = tokio::sync::watch::channel(false);
            let players = async {
                if let Err(e) = media::watch(&engine, &bus, &busy).await {
                    warn!("other devices do not see what plays here: {e}");
                }
                engine.set_media(None);
            };
            tokio::join!(battery, players, media::show(&engine, plays_here));
        }
    });
    let muter = Arc::new(CallMuter::with_bus(bus.clone()));
    let clipboard = Arc::new(Mutex::new(None));
    bus.object_server()
        .at(
            bus::PATH,
            Service {
                engine: engine.clone(),
                muter: muter.clone(),
                clipboard: clipboard.clone(),
            },
        )
        .await?;
    let service: InterfaceRef<Service> = bus.object_server().interface(bus::PATH).await?;
    // The desktop app calls ListDevices as soon as the name appears.
    bus.request_name(bus::NAME)
        .await
        .context("Selo is already running")?;
    info!("{} is ready", engine.name());

    let events = tokio::spawn(forward(
        engine.clone(),
        events,
        bus,
        service,
        muter.clone(),
        clipboard,
    ));
    tokio::spawn({
        let engine = engine.clone();
        async move {
            if let Err(e) = watch_sleep(&engine).await {
                warn!("suspend is not tracked: {e}");
            }
        }
    });
    engine.announce_ready();
    let connections = engine.clone();
    tokio::spawn(async move { connections.watch_peers(true).await });

    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
        r = events => r??,
    }
    muter.restore().await;
    engine.shutdown().await;
    Ok(())
}

/// Turns engine events into D-Bus signals and notifications.
async fn forward(
    engine: Engine,
    mut events: broadcast::Receiver<Event>,
    bus: Connection,
    service: InterfaceRef<Service>,
    muter: Arc<CallMuter>,
    clipboard: Arc<Mutex<Option<Arc<Clipboard>>>>,
) -> Result<()> {
    let notifier = Arc::new(Notifier::new(&bus, service.clone(), engine, muter).await?);
    bus.object_server()
        .at(bus::PATH, Replies(notifier.clone()))
        .await?;
    let players = bus.clone();
    tokio::spawn({
        let notifier = notifier.clone();
        async move {
            if let Err(e) = crate::desktop::watch(bus, &notifier).await {
                warn!("Desktop integration is unavailable: {e}");
            }
        }
    });
    tokio::spawn({
        let notifier = notifier.clone();
        async move { notifier.run().await }
    });
    let emitter = service.signal_emitter();
    // A phase can be reported more than once; notify about it only once.
    let mut told = HashSet::new();
    loop {
        match events.recv().await {
            Ok(Event::RelayWarning(message)) => {
                warn!("{message}");
                Service::relay_warning(emitter, &message).await?;
                notifier.relay_warning(&message).await;
            }
            Ok(Event::PeersChanged) => {
                Service::devices_changed(emitter).await?;
                notifier.rings().await;
            }
            Ok(Event::Paired(peer)) => {
                Service::paired(emitter, &peer.name).await?;
                notifier.paired(&peer.name).await;
            }
            Ok(Event::Transfer(t)) => {
                Service::transfer_changed(emitter, bus::describe(&t)).await?;
                let first = match t.phase {
                    Phase::Connecting | Phase::Active => false,
                    phase => told.insert((t.id.clone(), phase as u8)),
                };
                if t.phase.is_final() {
                    told.retain(|(id, _)| *id != t.id);
                    told.insert((t.id.clone(), t.phase as u8));
                }
                if first {
                    notifier.transfer(&t).await;
                }
            }
            Ok(Event::Clipboard(e)) => {
                let id = e.peer.to_string();
                let item = &e.item;
                Service::clipboard_received(
                    emitter,
                    &id,
                    &e.peer_name,
                    &item.text,
                    item.timestamp_ms,
                )
                .await?;
            }
            Ok(Event::ClipboardImage(e)) => {
                let (service, clipboard) = (service.clone(), clipboard.clone());
                // Decoding a photo takes a moment, and a call should not wait.
                tokio::spawn(async move {
                    if let Err(e) = show_image(&service, &clipboard, e).await {
                        warn!("could not put an image on the clipboard: {e:#}");
                    }
                });
            }
            Ok(Event::Notification(e)) => {
                let id = e.peer.to_string();
                let n = &e.notification;
                Service::notification_received(
                    emitter,
                    &id,
                    &e.peer_name,
                    &n.id,
                    &n.app,
                    &n.title,
                    &n.text,
                )
                .await?;
                notifier.remote_notification(&e).await;
            }
            Ok(Event::NotificationDismissed { peer, id }) => {
                notifier.dismiss_remote(peer, &id).await;
            }
            Ok(Event::Call(e)) => {
                let id = e.peer.to_string();
                let phase = bus::call_phase(e.call.phase);
                Service::call_received(
                    emitter,
                    &id,
                    &e.peer_name,
                    &e.call.caller,
                    &e.call.app,
                    phase,
                )
                .await?;
                notifier.call_alert(&e).await;
            }
            Ok(Event::MediaControl { control, .. }) => {
                let bus = players.clone();
                // A player that hangs must not hold up everything else.
                tokio::spawn(async move {
                    if let Err(e) = media::press(&bus, &control).await {
                        warn!("could not control {}: {e}", control.player);
                    }
                });
            }
            Ok(Event::FeaturesChanged(_)) => {
                let service = service.get().await;
                service.clipboard_sync_changed(emitter).await?;
                service.notification_sync_changed(emitter).await?;
                service.call_alerts_changed(emitter).await?;
                service.media_controls_changed(emitter).await?;
            }
            // Nothing of this computer's own is sent to other devices.
            Ok(Event::NotificationAction(_)) => {}
            Ok(Event::Ring(_) | Event::WakeKeyChanged) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return Ok(()),
        }
    }
}

async fn show_image(
    service: &InterfaceRef<Service>,
    clipboard: &Mutex<Option<Arc<Clipboard>>>,
    image: ClipboardImageEvent,
) -> Result<()> {
    let path = image.path.clone();
    let png = tokio::task::spawn_blocking(move || clipboard::as_png(&path)).await??;
    if let Some(clipboard) = clipboard.lock().await.as_ref()
        && clipboard.is_open()
    {
        clipboard.show(&image.path, &png)?;
    }
    let id = image.peer.to_string();
    let emitter = service.signal_emitter();
    let path = png.to_string_lossy();
    Service::clipboard_image_received(emitter, &id, &image.peer_name, &path).await?;
    Ok(())
}

/// Nobody sees these on a server, so phones need not send them. A desktop keeps
/// them through logins and logouts, so that nobody hears about each of those.
const ON_SCREEN: [&str; 6] = [
    content::NOTIFICATION,
    content::NOTIFICATION_DISMISS,
    content::CALL,
    content::BATTERY,
    content::MEDIA,
    content::MEDIA_CONTROL,
];
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

async fn shows_notifications(bus: &Connection) -> Result<bool> {
    let dbus = DBusProxy::new(bus).await?;
    // One that starts on demand has no owner yet.
    let on_demand = dbus.list_activatable_names().await?;
    Ok(on_demand.iter().any(|name| name.as_str() == NOTIFICATIONS)
        || dbus
            .name_has_owner(BusName::try_from(NOTIFICATIONS)?)
            .await?)
}

/// Waits for a desktop on a machine that seemed to have none.
async fn until_desktop(bus: &Connection) -> Result<()> {
    let dbus = DBusProxy::new(bus).await?;
    let mut appears = dbus
        .receive_name_owner_changed_with_args(&[(0, NOTIFICATIONS)])
        .await?;
    if !shows_notifications(bus).await? {
        appears.next().await.context("the bus is gone")?;
    }
    Ok(())
}

/// After a suspend every connection is stale and phones may be holding files
/// for us.
async fn watch_sleep(engine: &Engine) -> zbus::Result<()> {
    let system = Connection::system().await?;
    let mut signals = LoginProxy::new(&system)
        .await?
        .receive_prepare_for_sleep()
        .await?;
    while let Some(signal) = signals.next().await {
        if !signal.args()?.start {
            engine.network_changed().await;
            engine.announce_ready();
        }
    }
    Ok(())
}
