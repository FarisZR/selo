//! The Selo engine as a blocking API for app code. Every call may touch disk
//! or network, so call it off the main thread.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use selo_engine::{self as engine, EndpointId, Engine, Event, Network, Source};
use tokio::{runtime::Runtime, sync::broadcast::error::RecvError, task::JoinHandle};

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum SeloError {
    /// The message is written for the user.
    #[error("{0}")]
    Message(String),
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    NotTaken(String),
}

fn delivery_error(e: anyhow::Error) -> SeloError {
    match e
        .downcast_ref::<engine::Refused>()
        .and_then(|r| r.code.as_deref())
    {
        Some("busy") => SeloError::Busy(e.to_string()),
        Some("not_taken") => SeloError::NotTaken(e.to_string()),
        _ => e.into(),
    }
}

impl From<anyhow::Error> for SeloError {
    fn from(e: anyhow::Error) -> Self {
        // The outermost context is the readable one.
        Self::Message(e.to_string())
    }
}

type Result<T> = std::result::Result<T, SeloError>;

#[derive(Clone, Copy, uniffi::Enum)]
pub enum DeviceKind {
    Phone,
    Tablet,
    Laptop,
    Desktop,
}

#[derive(uniffi::Record)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub connected: bool,
    pub version_note: String,
    pub share: Features,
    /// Names of what it takes right now, such as "clipboard" or "call".
    pub receives: Vec<String>,
    /// Only while connected, and only if it has one.
    #[uniffi(default = None)]
    pub battery: Option<Battery>,
    /// What plays there. Only while connected.
    #[uniffi(default = None)]
    pub media: Option<Media>,
    /// Set while it rings because we asked it to, and shortly after.
    #[uniffi(default = None)]
    pub ring: Option<RingStatus>,
    #[uniffi(default = None)]
    pub last_seen_ms: Option<u64>,
}

#[derive(uniffi::Record)]
pub struct RingStatus {
    /// Asked to ring and not known to have stopped, so offer to stop it.
    pub on: bool,
    /// The last thing we asked for did not work.
    pub failed: bool,
    /// How it goes, for the user.
    pub note: String,
}

#[derive(Clone, Copy, uniffi::Record)]
pub struct Battery {
    pub percent: u8,
    /// False on a charger that is no longer charging, as when it is full.
    pub charging: bool,
}

/// What a device is playing, or has paused. The position is as of now, and
/// moves on by itself at `rate` while it plays.
#[derive(uniffi::Record)]
pub struct Media {
    /// Tells the players of a device apart.
    pub player: String,
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub position_ms: Option<u64>,
    /// Unknown for a live stream.
    pub duration_ms: Option<u64>,
    pub rate: f64,
    /// It can be paused, or continued if it is.
    pub can_toggle: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_seek: bool,
}

#[derive(uniffi::Enum)]
pub enum MediaAction {
    Play,
    Pause,
    Next,
    Previous,
    Seek { position_ms: u64 },
}

#[derive(Clone, Copy, uniffi::Enum)]
pub enum Phase {
    Connecting,
    Waiting,
    Active,
    Done,
    Failed,
    Cancelled,
}

#[derive(uniffi::Record)]
pub struct Transfer {
    pub id: String,
    pub device_id: String,
    pub device_name: String,
    pub incoming: bool,
    pub phase: Phase,
    pub names: Vec<String>,
    pub file_count: u32,
    pub text: Option<String>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub direct: bool,
    pub saved: Vec<String>,
    pub error: Option<String>,
    /// A web address that a paired device shared and a desktop should open.
    #[uniffi(default = None)]
    pub link: Option<String>,
    #[uniffi(default = None)]
    pub bytes_per_second: Option<u64>,
    #[uniffi(default = None)]
    pub seconds_remaining: Option<u64>,
}

/// An open file. The engine takes ownership of the descriptor.
#[derive(uniffi::Record)]
pub struct OpenFile {
    pub fd: i32,
    pub name: String,
    /// Its `content://` address, if `Files` can open that again after a restart.
    #[uniffi(default = None)]
    pub uri: Option<String>,
    /// The date that the provider of `uri` shows for it.
    #[uniffi(default = None)]
    pub modified_ms: Option<u64>,
}

#[cfg(unix)]
impl OpenFile {
    fn modified(&self) -> Option<std::time::SystemTime> {
        std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_millis(self.modified_ms?))
    }
}

/// Opens files again by their `content://` address.
#[uniffi::export(with_foreign)]
pub trait Files: Send + Sync {
    /// Gives nothing if the file is gone. Not named `open`, which is a
    /// keyword in Swift and breaks the generated header.
    fn reopen(&self, uri: String) -> Option<OpenFile>;
    /// No unfinished transfer needs this address any more.
    fn release(&self, uri: String);
}

/// Call once, before starting the engine.
#[cfg(unix)]
#[uniffi::export]
pub fn set_files(files: Arc<dyn Files>) {
    struct Opener(Arc<dyn Files>);
    impl engine::Platform for Opener {
        fn open(&self, uri: &str) -> Option<(std::fs::File, Option<std::time::SystemTime>)> {
            let file = self.0.reopen(uri.to_owned())?;
            Some((adopt(file.fd), file.modified()))
        }

        fn release(&self, uri: &str) {
            self.0.release(uri.to_owned());
        }
    }
    engine::set_platform(Box::new(Opener(files)));
}

#[cfg(unix)]
fn adopt(fd: i32) -> std::fs::File {
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: the caller hands over a detached descriptor.
    unsafe { OwnedFd::from_raw_fd(fd) }.into()
}

/// What this device shares with the others, and shows from them.
#[derive(Clone, Copy, uniffi::Record)]
pub struct Features {
    pub clipboard: bool,
    pub notifications: bool,
    pub calls: bool,
    pub media: bool,
}

#[derive(uniffi::Record)]
pub struct ClipboardEvent {
    pub device_id: String,
    pub device_name: String,
    pub id: String,
    pub text: String,
    pub timestamp_ms: u64,
    pub from_greeting: bool,
}

#[derive(uniffi::Record)]
pub struct ClipboardImageEvent {
    pub device_id: String,
    pub device_name: String,
    /// The engine removes this file once something newer arrives.
    pub path: String,
    /// "image/png" or "image/jpeg".
    pub mime: String,
}

#[derive(uniffi::Record)]
pub struct RemoteNotification {
    pub id: String,
    pub dismiss_id: Option<String>,
    pub app_id: String,
    pub app: String,
    pub title: String,
    pub text: String,
    pub timestamp_ms: u64,
    #[uniffi(default = [])]
    pub buttons: Vec<NotificationButton>,
}

#[derive(uniffi::Record)]
pub struct NotificationButton {
    pub id: String,
    pub title: String,
    /// It takes a text to send.
    pub reply: bool,
}

/// Presses a button of a notification on the device it came from.
#[derive(uniffi::Record)]
pub struct NotificationAction {
    /// Keep it when trying again, so that a reply is sent only once.
    pub id: String,
    /// The `dismiss_id` of the notification.
    pub notification: String,
    pub button: String,
    pub text: Option<String>,
}

#[derive(uniffi::Record)]
pub struct NotificationEvent {
    pub device_id: String,
    pub device_name: String,
    pub notification: RemoteNotification,
}

#[derive(Clone, Copy, uniffi::Enum)]
pub enum CallPhase {
    Ringing,
    Talking,
    Ended,
}

#[derive(uniffi::Record)]
pub struct CallAlert {
    pub id: String,
    pub caller: String,
    pub app: String,
    pub phase: CallPhase,
    pub timestamp_ms: u64,
}

#[derive(uniffi::Record)]
pub struct CallEvent {
    pub device_id: String,
    pub device_name: String,
    pub call: CallAlert,
}

/// A device wants this one to ring, or to stop. Answer with `report_ring`.
#[derive(uniffi::Record)]
pub struct RingEvent {
    pub device_id: String,
    pub device_name: String,
    pub id: String,
    pub on: bool,
}

#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    fn on_devices_changed(&self);
    fn on_relay_warning(&self, message: String);
    fn on_paired(&self, device: Device);
    /// Devices were removed; register for push again with the new key.
    fn on_wake_key_changed(&self);
    fn on_transfer(&self, transfer: Transfer);
    fn on_clipboard(&self, event: ClipboardEvent);
    fn on_clipboard_image(&self, event: ClipboardImageEvent);
    fn on_notification(&self, event: NotificationEvent);
    /// One of our notifications was dismissed on another device.
    fn on_notification_dismissed(&self, device_id: String, id: String);
    /// Another device pressed a button of one of our notifications. Returns
    /// what to tell the user there if that failed.
    fn on_notification_action(
        &self,
        device_id: String,
        action: NotificationAction,
    ) -> Option<String>;
    fn on_call(&self, event: CallEvent);
    /// Only apps that turn on "ring" with `set_receivable` get this.
    fn on_ring(&self, event: RingEvent);
    /// Another device pressed a button of `player`, from our `set_media`.
    fn on_media_control(&self, player: String, action: MediaAction);
    fn on_features_changed(&self, features: Features);
}

fn dispatch(listener: &dyn Listener, event: Event) {
    match event {
        Event::RelayWarning(message) => listener.on_relay_warning(message),
        Event::PeersChanged => listener.on_devices_changed(),
        Event::Paired(peer) => listener.on_paired(peer.into()),
        Event::WakeKeyChanged => listener.on_wake_key_changed(),
        Event::Transfer(t) => listener.on_transfer((*t).clone().into()),
        Event::Clipboard(e) => listener.on_clipboard(e.into()),
        Event::ClipboardImage(e) => listener.on_clipboard_image(ClipboardImageEvent {
            device_id: e.peer.to_string(),
            device_name: e.peer_name,
            path: e.path.to_string_lossy().into_owned(),
            mime: e.mime.into(),
        }),
        Event::Notification(e) => listener.on_notification(NotificationEvent {
            device_id: e.peer.to_string(),
            device_name: e.peer_name,
            notification: e.notification.into(),
        }),
        Event::NotificationDismissed { peer, id } => {
            listener.on_notification_dismissed(peer.to_string(), id);
        }
        Event::NotificationAction(e) => {
            let problem =
                listener.on_notification_action(e.peer.to_string(), e.action.clone().into());
            e.finish(problem.map_or(Ok(()), Err));
        }
        Event::Call(e) => listener.on_call(CallEvent {
            device_id: e.peer.to_string(),
            device_name: e.peer_name,
            call: e.call.into(),
        }),
        Event::Ring(e) => listener.on_ring(RingEvent {
            device_id: e.peer.to_string(),
            device_name: e.peer_name,
            id: e.id,
            on: e.on,
        }),
        Event::MediaControl { control, .. } => {
            listener.on_media_control(control.player, control.action.into());
        }
        Event::FeaturesChanged(f) => listener.on_features_changed(f.into()),
    }
}

#[derive(uniffi::Enum)]
pub enum DataBody {
    Bytes {
        bytes: Vec<u8>,
    },
    /// The engine owns this file until the client acknowledges the delivery.
    File {
        path: String,
    },
}

#[derive(uniffi::Record)]
pub struct ReceivedData {
    pub device_id: String,
    pub id: String,
    pub capability: String,
    pub payload: DataBody,
    pub replay: bool,
    /// Application metadata, absent when the sender supplied no value or JSON null.
    #[uniffi(default = None)]
    pub metadata_json: Option<String>,
}

impl From<engine::ReceivedData> for ReceivedData {
    fn from(data: engine::ReceivedData) -> Self {
        Self {
            device_id: data.peer.to_string(),
            id: data.id,
            capability: data.capability,
            payload: match data.payload {
                engine::DataBody::Bytes(bytes) => DataBody::Bytes { bytes },
                engine::DataBody::File(path) => DataBody::File {
                    path: path.to_string_lossy().into_owned(),
                },
            },
            replay: data.replay,
            metadata_json: (!data.metadata.is_null()).then(|| data.metadata.to_string()),
        }
    }
}

#[derive(uniffi::Object)]
pub struct Selo {
    engine: Engine,
    runtime: Runtime,
    peer_watch: Mutex<Option<(bool, JoinHandle<()>)>>,
}

/// Whether there is something to deliver, without starting an engine.
#[uniffi::export]
pub fn has_queued(data_dir: String) -> bool {
    engine::queued_for_anyone(data_dir.as_ref())
}

/// Whether an engine would have anything to deliver or announce.
#[uniffi::export]
pub fn needs_sync(data_dir: String) -> bool {
    engine::needs_sync(data_dir.as_ref())
}

#[uniffi::export]
impl Selo {
    #[uniffi::constructor]
    pub fn start(
        data_dir: String,
        download_dir: String,
        default_name: String,
        kind: DeviceKind,
        // What this app can make use of: "file", "text", "clipboard",
        // "notification", "call", "battery" or its own, like "org.example.todo".
        receives: Vec<String>,
        listener: Arc<dyn Listener>,
    ) -> Result<Arc<Self>> {
        Self::start_with_inbox(
            data_dir,
            download_dir,
            default_name,
            kind,
            receives,
            vec![],
            Some(listener),
        )
    }

    /// Choose which typed events this client wants to handle in its inbox.
    #[uniffi::constructor]
    pub fn start_with_inbox(
        data_dir: String,
        download_dir: String,
        default_name: String,
        kind: DeviceKind,
        receives: Vec<String>,
        inbox: Vec<String>,
        listener: Option<Arc<dyn Listener>>,
    ) -> Result<Arc<Self>> {
        init_logging();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(anyhow::Error::from)?;
        let engine = runtime.block_on(Engine::start_with_inbox(
            engine::Config {
                data_dir: data_dir.into(),
                download_dir: download_dir.into(),
                default_name,
                kind: match kind {
                    DeviceKind::Phone => engine::DeviceKind::Phone,
                    DeviceKind::Tablet => engine::DeviceKind::Tablet,
                    DeviceKind::Laptop => engine::DeviceKind::Laptop,
                    DeviceKind::Desktop => engine::DeviceKind::Desktop,
                },
                receives,
                network: Network::Internet { relays: Vec::new() },
                resident: cfg!(target_os = "macos"),
            },
            &inbox,
        ))?;
        if let Some(listener) = listener {
            let mut events = engine.events();
            runtime.spawn(async move {
                loop {
                    match events.recv().await {
                        Ok(event) => dispatch(listener.as_ref(), event),
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            });
        }
        Ok(Arc::new(Self {
            engine,
            runtime,
            peer_watch: Mutex::default(),
        }))
    }

    pub fn stop(&self) {
        self.set_peer_watch(false, false);
        self.runtime.block_on(self.engine.shutdown());
    }

    pub fn set_peer_watch(&self, enabled: bool, persistent: bool) {
        let mut watch = self.peer_watch.lock().unwrap();
        if enabled && watch.as_ref().is_some_and(|(mode, _)| *mode == persistent) {
            return;
        }
        if let Some((_, previous)) = watch.take() {
            previous.abort();
        }
        if enabled {
            let engine = self.engine.clone();
            let task = self
                .runtime
                .spawn(async move { engine.watch_peers(persistent).await });
            *watch = Some((persistent, task));
        }
    }

    pub fn name(&self) -> String {
        self.engine.name()
    }

    pub fn relay_url(&self) -> String {
        self.engine.relay_url()
    }

    pub fn set_relay_url(&self, url: String) -> Result<()> {
        Ok(self.runtime.block_on(self.engine.set_relay_url(&url))?)
    }

    pub fn set_name(&self, name: String) {
        let _guard = self.runtime.enter();
        self.engine.set_name(&name);
    }

    /// Names the group of devices that trust each other, once there is one.
    pub fn mesh_id(&self) -> Option<String> {
        self.engine.mesh_id()
    }

    pub fn features(&self) -> Features {
        self.engine.features().into()
    }

    pub fn set_features(&self, features: Features) {
        let _guard = self.runtime.enter();
        self.engine.set_features(features.into());
    }

    /// Changes the receive list until restart. Only connected devices are told now.
    pub fn set_receivable(&self, names: Vec<String>, on: bool) -> Result<()> {
        let _guard = self.runtime.enter();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        Ok(self.engine.set_receivable(&names, on)?)
    }

    /// Whether a connected device shows the battery of this one. Follow it
    /// only while this is true, and ask again whenever the devices changed.
    pub fn battery_wanted(&self) -> bool {
        self.engine.battery_wanted()
    }

    /// The level of this device, or nothing once it is no longer followed.
    pub fn set_battery(&self, battery: Option<Battery>) {
        self.engine.set_battery(battery.map(|b| engine::Battery {
            percent: b.percent,
            charging: b.charging,
        }));
    }

    /// Whether another device shows what plays here. Follow the players only
    /// while this is true, and ask again whenever the devices changed.
    pub fn media_wanted(&self) -> bool {
        self.engine.media_wanted()
    }

    /// What plays here, or nothing once that ends or is no longer followed.
    /// Report every change except the passing of time.
    pub fn set_media(&self, media: Option<Media>) {
        let _guard = self.runtime.enter();
        self.engine.set_media(media.map(Into::into));
    }

    /// Presses a button of what `Device.media` shows. The new state arrives
    /// there as well.
    pub fn control_media(&self, device: String, action: MediaAction) -> Result<()> {
        let press = self.engine.control_media(parse_id(&device)?, action.into());
        Ok(self.runtime.block_on(press)?)
    }

    pub fn set_device_features(&self, device: String, features: Features) -> Result<()> {
        self.engine
            .set_peer_features(parse_id(&device)?, features.into())?;
        Ok(())
    }

    pub fn devices(&self) -> Vec<Device> {
        self.engine.peers().into_iter().map(Into::into).collect()
    }

    pub fn transfers(&self) -> Vec<Transfer> {
        self.engine
            .transfers()
            .into_iter()
            .map(|t| (*t).clone().into())
            .collect()
    }

    pub fn clear_finished(&self) {
        self.engine.clear_finished();
    }

    pub fn start_receiving(&self) -> Result<ReceiveCode> {
        let (link, id) = self.runtime.block_on(self.engine.start_receiving())?;
        Ok(ReceiveCode { link, id })
    }

    pub fn stop_receiving(&self, id: String) {
        self.engine.stop_receiving(&id);
    }

    #[cfg(unix)]
    pub fn send_once(
        &self,
        code: String,
        files: Vec<OpenFile>,
        text: Option<String>,
    ) -> Result<String> {
        let sources = self.open_sources(files)?;
        let _guard = self.runtime.enter();
        Ok(self
            .engine
            .send_once(&code, sources.clone(), text)
            .inspect_err(|_| self.engine.release_unused(&sources))?)
    }

    pub fn start_pairing(&self) -> Result<String> {
        Ok(self.runtime.block_on(self.engine.start_pairing())?)
    }

    pub fn stop_pairing(&self) {
        self.engine.stop_pairing();
    }

    pub fn pair(&self, link: String) -> Result<Device> {
        Ok(self.runtime.block_on(self.engine.pair(&link))?.into())
    }

    pub fn unpair(&self, device: String) -> Result<()> {
        let id = parse_id(&device)?;
        self.runtime.block_on(self.engine.unpair(id));
        Ok(())
    }

    /// Optional metadata is a JSON value defined by the capability.
    #[uniffi::method(default(metadata_json = None))]
    pub fn send_data(
        &self,
        device: String,
        capability: String,
        payload: Vec<u8>,
        metadata_json: Option<String>,
    ) -> Result<String> {
        let _guard = self.runtime.enter();
        self.engine
            .send_data_with_metadata(
                parse_id(&device)?,
                &capability,
                &payload,
                parse_metadata(metadata_json)?,
            )
            .map_err(delivery_error)
    }

    /// Queue a stream from a borrowed file. Keep the source available and
    /// unchanged until the transfer finishes, including across restarts.
    #[uniffi::method(default(metadata_json = None))]
    pub fn send_data_path(
        &self,
        device: String,
        capability: String,
        path: String,
        metadata_json: Option<String>,
    ) -> Result<String> {
        let _guard = self.runtime.enter();
        self.engine
            .send_data_path_with_metadata(
                parse_id(&device)?,
                &capability,
                path.as_ref(),
                parse_metadata(metadata_json)?,
            )
            .map_err(delivery_error)
    }

    #[uniffi::method(default(metadata_json = None))]
    pub fn send_live(
        &self,
        device: String,
        capability: String,
        payload: Vec<u8>,
        metadata_json: Option<String>,
    ) -> Result<()> {
        self.runtime
            .block_on(self.engine.send_live_with_metadata(
                parse_id(&device)?,
                &capability,
                &payload,
                parse_metadata(metadata_json)?,
            ))
            .map_err(delivery_error)
    }

    pub fn pending_data(&self) -> Vec<ReceivedData> {
        self.engine
            .pending_data()
            .into_iter()
            .map(Into::into)
            .collect()
    }

    /// Wait on a background thread. Stopping the engine releases the wait.
    pub fn next_data(&self) -> Option<ReceivedData> {
        self.runtime
            .block_on(self.engine.next_data())
            .map(Into::into)
    }

    /// Removes the delivery and its file. Read or copy the payload first.
    pub fn acknowledge_data(&self, device: String, capability: String, id: String) -> Result<()> {
        Ok(self
            .engine
            .acknowledge_data(parse_id(&device)?, &capability, &id)?)
    }

    pub fn send_text(&self, device: String, text: String) -> Result<String> {
        let _guard = self.runtime.enter();
        Ok(self.engine.send_text(parse_id(&device)?, text)?)
    }

    /// Sends files another app shared with us. Streams that are not plain
    /// files are read to the end first.
    #[cfg(unix)]
    pub fn send_files(&self, device: String, files: Vec<OpenFile>) -> Result<String> {
        Ok(self.send_files_many(vec![device], files)?.remove(0))
    }

    /// Like `send_files`, with one transfer for each device.
    #[cfg(unix)]
    pub fn send_files_many(
        &self,
        devices: Vec<String>,
        files: Vec<OpenFile>,
    ) -> Result<Vec<String>> {
        let sources = self.open_sources(files)?;
        let ids = parse_ids(&devices)?;
        let _guard = self.runtime.enter();
        Ok(self
            .engine
            .send_many(&ids, sources.clone())
            .inspect_err(|_| self.engine.release_unused(&sources))?)
    }

    /// Files already imported into app storage by a document picker or share extension.
    pub fn send_staged_many(
        &self,
        devices: Vec<String>,
        paths: Vec<String>,
    ) -> Result<Vec<String>> {
        let ids = parse_ids(&devices)?;
        let paths = paths.into_iter().map(PathBuf::from).collect::<Vec<_>>();
        let _guard = self.runtime.enter();
        Ok(self.engine.send_staged_many(&ids, &paths)?)
    }

    pub fn send_text_many(&self, devices: Vec<String>, text: String) -> Result<Vec<String>> {
        let ids = parse_ids(&devices)?;
        let _guard = self.runtime.enter();
        Ok(self.engine.send_text_many(&ids, text)?)
    }

    /// Shares copied text with `devices`, or with all of them. `explicit`
    /// means that the user asked for it, rather than just copied something.
    pub fn set_clipboard(
        &self,
        text: String,
        devices: Option<Vec<String>>,
        explicit: bool,
    ) -> Result<()> {
        let ids = devices.as_deref().map(parse_ids).transpose()?;
        let _guard = self.runtime.enter();
        Ok(self.engine.set_clipboard(text, ids, explicit)?)
    }

    /// Shares copied text and waits until each peer receives it, returning how
    /// many peers succeeded.
    pub fn push_clipboard_now(
        &self,
        text: String,
        devices: Option<Vec<String>>,
        explicit: bool,
    ) -> Result<u32> {
        let ids = devices.as_deref().map(parse_ids).transpose()?;
        let count = self
            .runtime
            .block_on(self.engine.send_clipboard_now(text, ids, explicit))?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Like [`Selo::set_clipboard`], for a file with a PNG or JPEG image. It is only
    /// needed until this returns.
    pub fn set_clipboard_image(
        &self,
        path: String,
        devices: Option<Vec<String>>,
        explicit: bool,
    ) -> Result<()> {
        let ids = devices.as_deref().map(parse_ids).transpose()?;
        let image = engine::read_clipboard_image(path.as_ref())?;
        let _guard = self.runtime.enter();
        Ok(self.engine.set_clipboard_image(image, ids, explicit)?)
    }

    /// Like [`Selo::push_clipboard_now`], for a file with a PNG or JPEG image.
    pub fn push_clipboard_image_now(
        &self,
        path: String,
        devices: Option<Vec<String>>,
        explicit: bool,
    ) -> Result<u32> {
        let ids = devices.as_deref().map(parse_ids).transpose()?;
        let image = engine::read_clipboard_image(path.as_ref())?;
        let sending = self.engine.send_clipboard_image_now(image, ids, explicit);
        let count = self.runtime.block_on(sending)?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    pub fn latest_clipboard(&self) -> Option<ClipboardEvent> {
        self.engine.latest_clipboard().map(Into::into)
    }

    pub fn push_notification(
        &self,
        notification: RemoteNotification,
        devices: Vec<String>,
    ) -> Result<()> {
        let ids = parse_ids(&devices)?;
        let _guard = self.runtime.enter();
        self.engine
            .push_notification_to(notification.into(), Some(&ids));
        Ok(())
    }

    /// Tells `device` that its notification was dismissed here.
    pub fn dismiss_notification(&self, device: String, id: String) -> Result<()> {
        let device = parse_id(&device)?;
        let _guard = self.runtime.enter();
        self.engine.dismiss_notification(device, id);
        Ok(())
    }

    /// Presses a button of a notification from `device` there. Waits until it
    /// is done, which can take a minute if that device has to be woken. The
    /// error says whether a reply went out.
    pub fn act_on_notification(&self, device: String, action: NotificationAction) -> Result<()> {
        let device = parse_id(&device)?;
        let act = self.engine.act_on_notification(device, action.into());
        Ok(self.runtime.block_on(act)?)
    }

    pub fn push_call(&self, call: CallAlert) {
        let _guard = self.runtime.enter();
        self.engine.push_call(call.into());
    }

    pub fn end_call_on(&self, device: String, id: String) -> Result<()> {
        let _guard = self.runtime.enter();
        self.engine.end_call_on(parse_id(&device)?, id);
        Ok(())
    }

    /// Makes `device` ring until someone stops it, here with `on` false or
    /// there. Returns at once; `Device.ring` tells how it goes.
    pub fn ring(&self, device: String, on: bool) -> Result<()> {
        let _guard = self.runtime.enter();
        Ok(self.engine.ring(parse_id(&device)?, on)?)
    }

    /// Answers `on_ring` when this device starts or stops ringing, or cannot
    /// ring because of `problem`, which is shown to the user there.
    pub fn report_ring(
        &self,
        device: String,
        id: String,
        on: bool,
        problem: Option<String>,
    ) -> Result<()> {
        let device = parse_id(&device)?;
        let _guard = self.runtime.enter();
        self.engine.report_ring(device, id, on, problem);
        Ok(())
    }

    pub fn cancel(&self, transfer: String) {
        self.engine.cancel(&transfer);
    }

    /// Copies lent files so the queue survives the end of this process.
    pub fn park(&self) {
        self.engine.park();
    }

    pub fn is_busy(&self) -> bool {
        self.engine.is_busy()
    }

    pub fn is_pending(&self) -> bool {
        self.engine.is_pending()
    }

    pub fn vapid_public_key(&self) -> Result<String> {
        Ok(self.engine.vapid_public_key()?)
    }

    pub fn has_wake_target(&self) -> bool {
        self.engine.has_wake_target()
    }

    pub fn set_wake_target(&self, url: String, p256dh: String, auth: String) -> Result<()> {
        let _guard = self.runtime.enter();
        Ok(self.engine.set_wake_target(url, p256dh, auth)?)
    }

    pub fn handle_wake(&self, body: Vec<u8>) -> Result<()> {
        let _guard = self.runtime.enter();
        Ok(self.engine.handle_wake(&body)?)
    }

    pub fn sync(&self) {
        let _guard = self.runtime.enter();
        self.engine.sync();
    }

    pub fn announce_ready(&self) {
        let _guard = self.runtime.enter();
        self.engine.announce_ready();
    }

    pub fn probe(&self) {
        let _guard = self.runtime.enter();
        self.engine.probe();
    }

    pub fn network_changed(&self) {
        self.runtime.block_on(self.engine.network_changed());
    }
}

#[derive(uniffi::Record)]
pub struct NotificationApp {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

#[derive(uniffi::Record)]
pub struct NotificationApps {
    pub block_new: bool,
    pub apps: Vec<NotificationApp>,
}

#[uniffi::export]
impl Selo {
    /// Desktop paths can be reopened after a restart, including folder contents.
    pub fn send_paths_many(&self, devices: Vec<String>, paths: Vec<String>) -> Result<Vec<String>> {
        let ids = parse_ids(&devices)?;
        let paths = paths.into_iter().map(PathBuf::from).collect::<Vec<_>>();
        let _guard = self.runtime.enter();
        Ok(self.engine.send_paths_many(&ids, &paths)?)
    }

    pub fn send_paths_once(&self, code: String, paths: Vec<String>) -> Result<String> {
        let paths = paths.into_iter().map(PathBuf::from).collect::<Vec<_>>();
        let _guard = self.runtime.enter();
        Ok(self.engine.send_paths_once(&code, &paths)?)
    }

    pub fn notification_apps(&self, device: String) -> Result<NotificationApps> {
        let filter = self.engine.notification_apps(parse_id(&device)?)?;
        Ok(NotificationApps {
            block_new: filter.block_new,
            apps: filter
                .apps
                .into_iter()
                .map(|(id, (name, enabled))| NotificationApp { id, name, enabled })
                .collect(),
        })
    }

    pub fn set_notification_app(
        &self,
        device: String,
        app: Option<String>,
        enabled: bool,
    ) -> Result<()> {
        Ok(self
            .engine
            .set_notification_app(parse_id(&device)?, app.as_deref(), enabled)?)
    }
}

#[derive(uniffi::Record)]
pub struct ReceiveCode {
    pub link: String,
    pub id: String,
}

#[cfg(unix)]
impl Selo {
    fn open_sources(&self, files: Vec<OpenFile>) -> Result<Vec<Source>> {
        // Take ownership of every descriptor before anything can fail.
        let files: Vec<_> = files
            .into_iter()
            .map(|f| (adopt(f.fd), f.modified(), f.name, f.uri))
            .collect();
        let sources = files
            .into_iter()
            .map(|(mut file, modified, name, uri)| {
                if file.metadata()?.is_file() {
                    return match uri {
                        Some(uri) => Source::from_uri(&file, name, uri, modified),
                        None => Source::from_file(file, name, None),
                    };
                }
                let dir = self.engine.spool_dir().join("streams");
                let path = engine::spool(&mut file, &dir, &name)?;
                let copy = std::fs::File::open(&path)?;
                // The open handle keeps the data; parking copies it again
                // only if the transfer outlives the process.
                std::fs::remove_file(&path)?;
                Source::from_file(copy, name, None)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(sources)
    }
}

/// Whether a wake-up only says "I am back" rather than "I have something".
#[uniffi::export]
pub fn wake_is_ready_notice(body: Vec<u8>) -> bool {
    engine::wake_is_ready_notice(&body)
}

/// A push can arrive before there is a running engine.
#[uniffi::export]
pub fn dispatch_inline(
    body: Vec<u8>,
    paired: Vec<String>,
    receives: Vec<String>,
    features: Features,
    listener: Arc<dyn Listener>,
) -> bool {
    engine::dispatch_inline(
        &body,
        &receives,
        features.into(),
        |peer| paired.contains(&peer.to_string()),
        |event| dispatch(listener.as_ref(), event),
    )
}

fn parse_ids(ids: &[String]) -> Result<Vec<EndpointId>> {
    ids.iter().map(|id| parse_id(id)).collect()
}

fn parse_id(id: &str) -> Result<EndpointId> {
    id.parse()
        .map_err(|_| SeloError::Message("Unknown device".into()))
}

fn parse_metadata(json: Option<String>) -> Result<serde_json::Value> {
    let Some(json) = json else {
        return Ok(serde_json::Value::Null);
    };
    serde_json::from_str(&json).map_err(|_| SeloError::Message("Invalid metadata JSON".into()))
}

impl From<engine::Peer> for Device {
    fn from(p: engine::Peer) -> Self {
        Self {
            id: p.id.to_string(),
            name: p.name,
            kind: match p.kind {
                engine::DeviceKind::Phone => DeviceKind::Phone,
                engine::DeviceKind::Tablet => DeviceKind::Tablet,
                engine::DeviceKind::Laptop => DeviceKind::Laptop,
                engine::DeviceKind::Desktop => DeviceKind::Desktop,
            },
            connected: p.connected,
            last_seen_ms: p.last_seen_ms,
            version_note: p.version_note,
            share: p.share.into(),
            receives: p.receives.into_iter().collect(),
            battery: p.battery.map(|b| Battery {
                percent: b.percent,
                charging: b.charging,
            }),
            media: p.media.map(Into::into),
            ring: p.ring.map(|r| RingStatus {
                on: r.on,
                failed: r.failed,
                note: r.note,
            }),
        }
    }
}

impl From<engine::Transfer> for Transfer {
    fn from(t: engine::Transfer) -> Self {
        Self {
            link: t.link(),
            id: t.id,
            device_id: t.peer.to_string(),
            device_name: t.peer_name,
            incoming: t.direction == engine::Direction::Receive,
            phase: match t.phase {
                engine::Phase::Connecting => Phase::Connecting,
                engine::Phase::Waiting => Phase::Waiting,
                engine::Phase::Active => Phase::Active,
                engine::Phase::Done => Phase::Done,
                engine::Phase::Failed => Phase::Failed,
                engine::Phase::Cancelled => Phase::Cancelled,
            },
            names: t.names,
            file_count: t.file_count as u32,
            text: t.text,
            bytes_done: t.bytes_done,
            bytes_total: t.bytes_total,
            bytes_per_second: t.bytes_per_second,
            seconds_remaining: t.seconds_remaining,
            direct: t.direct,
            saved: t
                .saved
                .into_iter()
                .map(|p: PathBuf| p.to_string_lossy().into_owned())
                .collect(),
            error: t.error,
        }
    }
}

impl From<Features> for engine::Features {
    fn from(f: Features) -> Self {
        Self {
            clipboard: f.clipboard,
            notifications: f.notifications,
            calls: f.calls,
            media: f.media,
        }
    }
}

impl From<engine::Features> for Features {
    fn from(f: engine::Features) -> Self {
        Self {
            clipboard: f.clipboard,
            notifications: f.notifications,
            calls: f.calls,
            media: f.media,
        }
    }
}

impl From<engine::ClipboardEvent> for ClipboardEvent {
    fn from(e: engine::ClipboardEvent) -> Self {
        Self {
            device_id: e.peer.to_string(),
            device_name: e.peer_name,
            id: e.item.id,
            text: e.item.text,
            timestamp_ms: e.item.timestamp_ms,
            from_greeting: e.from_greeting,
        }
    }
}

impl From<engine::RemoteNotification> for RemoteNotification {
    fn from(n: engine::RemoteNotification) -> Self {
        Self {
            id: n.id,
            dismiss_id: n.dismiss_id,
            app_id: n.app_id,
            app: n.app,
            title: n.title,
            text: n.text,
            timestamp_ms: n.timestamp_ms,
            buttons: n
                .buttons
                .into_iter()
                .map(|b| NotificationButton {
                    id: b.id,
                    title: b.title,
                    reply: b.reply,
                })
                .collect(),
        }
    }
}

impl From<engine::NotificationAction> for NotificationAction {
    fn from(a: engine::NotificationAction) -> Self {
        Self {
            id: a.id,
            notification: a.notification,
            button: a.button,
            text: a.text,
        }
    }
}

impl From<NotificationAction> for engine::NotificationAction {
    fn from(a: NotificationAction) -> Self {
        Self {
            id: a.id,
            notification: a.notification,
            button: a.button,
            text: a.text,
        }
    }
}

impl From<RemoteNotification> for engine::RemoteNotification {
    fn from(n: RemoteNotification) -> Self {
        Self {
            id: n.id,
            dismiss_id: n.dismiss_id,
            app_id: n.app_id,
            app: n.app,
            title: n.title,
            text: n.text,
            timestamp_ms: n.timestamp_ms,
            buttons: n
                .buttons
                .into_iter()
                .map(|b| engine::NotificationButton {
                    id: b.id,
                    title: b.title,
                    reply: b.reply,
                })
                .collect(),
        }
    }
}

impl From<engine::CallAlert> for CallAlert {
    fn from(c: engine::CallAlert) -> Self {
        Self {
            id: c.id,
            caller: c.caller,
            app: c.app,
            phase: match c.phase {
                engine::CallPhase::Ringing => CallPhase::Ringing,
                engine::CallPhase::Talking => CallPhase::Talking,
                engine::CallPhase::Ended => CallPhase::Ended,
            },
            timestamp_ms: c.timestamp_ms,
        }
    }
}

impl From<CallAlert> for engine::CallAlert {
    fn from(c: CallAlert) -> Self {
        Self {
            id: c.id,
            caller: c.caller,
            app: c.app,
            phase: match c.phase {
                CallPhase::Ringing => engine::CallPhase::Ringing,
                CallPhase::Talking => engine::CallPhase::Talking,
                CallPhase::Ended => engine::CallPhase::Ended,
            },
            timestamp_ms: c.timestamp_ms,
        }
    }
}

impl From<engine::Media> for Media {
    fn from(m: engine::Media) -> Self {
        Self {
            player: m.player,
            app: m.app,
            title: m.title,
            artist: m.artist,
            playing: m.playing,
            position_ms: m.position_ms,
            duration_ms: m.duration_ms,
            rate: m.rate,
            can_toggle: m.can_toggle,
            can_next: m.can_next,
            can_previous: m.can_previous,
            can_seek: m.can_seek,
        }
    }
}

impl From<Media> for engine::Media {
    fn from(m: Media) -> Self {
        Self {
            player: m.player,
            app: m.app,
            title: m.title,
            artist: m.artist,
            playing: m.playing,
            position_ms: m.position_ms,
            duration_ms: m.duration_ms,
            rate: m.rate,
            can_toggle: m.can_toggle,
            can_next: m.can_next,
            can_previous: m.can_previous,
            can_seek: m.can_seek,
        }
    }
}

impl From<engine::MediaAction> for MediaAction {
    fn from(a: engine::MediaAction) -> Self {
        match a {
            engine::MediaAction::Play => Self::Play,
            engine::MediaAction::Pause => Self::Pause,
            engine::MediaAction::Next => Self::Next,
            engine::MediaAction::Previous => Self::Previous,
            engine::MediaAction::Seek { position_ms } => Self::Seek { position_ms },
        }
    }
}

impl From<MediaAction> for engine::MediaAction {
    fn from(a: MediaAction) -> Self {
        match a {
            MediaAction::Play => Self::Play,
            MediaAction::Pause => Self::Pause,
            MediaAction::Next => Self::Next,
            MediaAction::Previous => Self::Previous,
            MediaAction::Seek { position_ms } => Self::Seek { position_ms },
        }
    }
}

fn init_logging() {
    #[cfg(target_os = "android")]
    {
        use tracing_subscriber::prelude::*;
        let filter = if cfg!(debug_assertions) {
            "warn,iroh=error,selo_engine=debug"
        } else {
            "warn,iroh=warn,selo_engine=info"
        };
        let _ = tracing_subscriber::registry()
            .with(tracing_subscriber::EnvFilter::new(filter))
            .with(paranoid_android::layer("selo"))
            .try_init();
    }
}

/// Lets native networking code read the system's DNS settings.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_fariszr_selo_Native_init(
    env: jni::JNIEnv,
    _class: jni::objects::JObject,
    context: jni::objects::JObject,
) {
    static CONTEXT: std::sync::OnceLock<jni::objects::GlobalRef> = std::sync::OnceLock::new();
    let (Ok(vm), Ok(global)) = (env.get_java_vm(), env.new_global_ref(&context)) else {
        return;
    };
    let context = global.as_raw().cast();
    if CONTEXT.set(global).is_ok() {
        // SAFETY: the VM outlives us and the context is held by CONTEXT.
        unsafe {
            ndk_context::initialize_android_context(vm.get_java_vm_pointer().cast(), context)
        };
    }
}

#[cfg(feature = "desktop-cli")]
selo_commands::uniffi_reexport_scaffolding!();
