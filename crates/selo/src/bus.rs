//! The D-Bus interface between the daemon and everything with a face: the
//! command line, the app window, the shell integrations and the file manager menus.

use crate::i18n::{message, tr};
use std::{
    collections::HashMap,
    ffi::OsStr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use selo_engine::{
    CallPhase, DeviceKind, Direction, EndpointId, Engine, Features, Phase, Transfer, content,
};
use tokio::sync::Mutex;
use zbus::{
    Connection, OwnedVariant, Variant, connection, fdo, interface, object_server::SignalEmitter,
};

use crate::{
    audio::{self, CallMuter},
    clipboard::Clipboard,
    system,
};

pub const NAME: &str = "io.github.fariszr.Selo";
pub const PATH: &str = "/io/github/fariszr/Selo";

const BUS_ERROR: &str =
    "Could not connect to the user D-Bus session (is dbus-user-session running?)";

fn resolve_fallback_bus_address(
    dbus_env: Option<&OsStr>,
    xdg_env: Option<&OsStr>,
    runtime_bus_path: &Path,
) -> Option<String> {
    let unset = |v: Option<&OsStr>| v.is_none_or(OsStr::is_empty);
    if unset(dbus_env) && unset(xdg_env) && runtime_bus_path.exists() {
        return Some(format!("unix:path={}", runtime_bus_path.display()));
    }
    None
}

fn fallback_bus_address() -> Option<String> {
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    let runtime_bus = PathBuf::from(format!("/run/user/{uid}/bus"));
    resolve_fallback_bus_address(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        &runtime_bus,
    )
}

pub fn session_builder() -> connection::Builder<'static> {
    match fallback_bus_address() {
        Some(addr) => connection::Builder::address(addr.as_str()),
        None => connection::Builder::session(),
    }
}

pub async fn session_connection() -> Result<Connection> {
    match Connection::session().await {
        Ok(conn) => Ok(conn),
        Err(err) => {
            if let Some(addr) = fallback_bus_address() {
                connection::Builder::address(addr.as_str())
                    .build()
                    .await
                    .context(BUS_ERROR)
            } else {
                Err(err).context(BUS_ERROR)
            }
        }
    }
}

pub type Dict = HashMap<String, OwnedVariant>;
/// Id, name, kind, connected, receive list. One snapshot for destination pickers.
pub type DeviceRow = (String, String, String, bool, Vec<String>);
/// App id, display name, allowed on this computer.
pub type NotificationAppRow = (String, String, bool);

/// The engine silently skips longer texts, which is right for something that
/// was merely copied but not for something the user asked to send.
const MAX_CLIPBOARD: usize = 256 * 1024;

pub struct Service {
    pub engine: Engine,
    pub muter: Arc<CallMuter>,
    pub clipboard: Arc<Mutex<Option<Arc<Clipboard>>>>,
}

fn failed(e: anyhow::Error) -> fdo::Error {
    fdo::Error::Failed(e.to_string())
}

fn device(id: &str) -> fdo::Result<EndpointId> {
    id.parse()
        .map_err(|_| fdo::Error::InvalidArgs("unknown device".into()))
}

fn devices(ids: &[String]) -> fdo::Result<Vec<EndpointId>> {
    ids.iter().map(|id| device(id)).collect()
}

// A file chosen inside Flatpak may live under /run/user/UID/doc only
// until logout. Save its host path so the daemon can reopen it after reboot.
async fn local_paths(bus: &Connection, files: &[String]) -> fdo::Result<Vec<PathBuf>> {
    let docs = std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("doc"));
    let mut paths = Vec::with_capacity(files.len());
    for file in files {
        let mut path = to_path(file)
            .ok_or_else(|| fdo::Error::InvalidArgs("only local files can be sent".into()))?;
        if let Some(docs) = &docs
            && let Ok(relative) = path.strip_prefix(docs)
            && let Some((id, rest)) = relative.to_str().and_then(|s| s.split_once('/'))
        {
            let portal = "org.freedesktop.portal.Documents";
            let info = bus
                .call_method(
                    Some(portal),
                    "/org/freedesktop/portal/documents",
                    Some(portal),
                    "Info",
                    &(id,),
                )
                .await?;
            let (bytes, _): (Vec<u8>, HashMap<String, Vec<String>>) = info.body().deserialize()?;
            path = document_path(&bytes, Path::new(rest))
                .ok_or_else(|| fdo::Error::InvalidArgs("Choose the file again".into()))?;
        }
        paths.push(path);
    }
    Ok(paths)
}

fn document_path(bytes: &[u8], selected: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let host = Path::new(OsStr::from_bytes(bytes.strip_suffix(&[0]).unwrap_or(bytes)));
    let rest = selected.strip_prefix(host.file_name()?).ok()?;
    if !host.is_absolute()
        || !rest
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(if rest.as_os_str().is_empty() {
        host.to_owned()
    } else {
        host.join(rest)
    })
}

/// Walking a large folder must not hold up the bus.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> fdo::Result<T> {
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let _guard = handle.enter();
        work()
    })
    .await
    .map_err(|e| fdo::Error::Failed(e.to_string()))?
    .map_err(failed)
}

fn check_clipboard(text: &str) -> fdo::Result<()> {
    if text.is_empty() {
        return Err(fdo::Error::InvalidArgs("there is no text to send".into()));
    }
    if text.len() > MAX_CLIPBOARD {
        return Err(fdo::Error::InvalidArgs(
            "this text is too long, send it as a file".into(),
        ));
    }
    Ok(())
}

fn qr_modules(link: &str) -> fdo::Result<(u32, Vec<u8>)> {
    let code = qrcode::QrCode::with_error_correction_level(link, qrcode::EcLevel::L)
        .map_err(|e| fdo::Error::Failed(e.to_string()))?;
    let modules = code
        .to_colors()
        .iter()
        .map(|c| u8::from(*c == qrcode::Color::Dark))
        .collect();
    Ok((code.width() as u32, modules))
}

#[interface(name = "io.github.fariszr.Selo1")]
impl Service {
    fn get_crash_reporting(&self) -> fdo::Result<bool> {
        if !crate::reports::available() {
            return Err(fdo::Error::NotSupported(
                "Crash reporting unavailable".into(),
            ));
        }
        Ok(crate::reports::enabled())
    }

    fn set_crash_reporting(&self, enabled: bool) -> fdo::Result<()> {
        crate::reports::set_enabled(enabled).map_err(|error| failed(error.into()))
    }

    fn report_gui_error(&self, component: &str, line: u32) {
        crate::reports::gui_error(component, line);
    }

    fn list_devices(&self) -> Vec<DeviceRow> {
        self.engine
            .peers()
            .into_iter()
            .map(|p| {
                (
                    p.id.to_string(),
                    p.name,
                    kind(p.kind).into(),
                    p.connected,
                    p.receives.into_iter().collect(),
                )
            })
            .collect()
    }

    fn device_last_seen(&self) -> HashMap<String, u64> {
        self.engine
            .peers()
            .into_iter()
            .filter_map(|p| Some((p.id.to_string(), p.last_seen_ms?)))
            .collect()
    }

    fn device_version_notes(&self) -> HashMap<String, String> {
        self.engine
            .peers()
            .into_iter()
            .filter(|p| !p.version_note.is_empty())
            .map(|p| (p.id.to_string(), p.version_note))
            .collect()
    }

    /// Percent, and whether it is charging, of connected devices that told.
    fn device_batteries(&self) -> HashMap<String, (u8, bool)> {
        let peers = self.engine.peers().into_iter();
        peers
            .filter_map(|p| Some((p.id.to_string(), p.battery?)))
            .map(|(id, battery)| (id, (battery.percent, battery.charging)))
            .collect()
    }

    /// Makes a device ring until someone stops it, or stops it.
    fn ring(&self, device_id: &str, on: bool) -> fdo::Result<()> {
        self.engine.ring(device(device_id)?, on).map_err(failed)
    }

    /// Keep a request visible even if the device withdraws `ring` before
    /// reporting the outcome. Use `ListDevices` to decide which actions to offer.
    fn device_rings(&self) -> HashMap<String, (bool, bool, String)> {
        let peers = self.engine.peers().into_iter();
        peers
            .filter_map(|p| {
                let takes = p.receives.contains(content::RING);
                let ring = match p.ring {
                    Some(ring) => (ring.on, ring.failed, ring.note),
                    None if takes => Default::default(),
                    _ => return None,
                };
                Some((p.id.to_string(), ring))
            })
            .collect()
    }

    fn list_transfers(&self) -> Vec<Dict> {
        self.engine
            .transfers()
            .iter()
            .map(|t| describe(t))
            .collect()
    }

    /// Sends files and folders, given as `file://` addresses or paths.
    async fn send(
        &self,
        #[zbus(connection)] bus: &Connection,
        device_id: &str,
        files: Vec<String>,
    ) -> fdo::Result<String> {
        let id = device(device_id)?;
        let paths = local_paths(bus, &files).await?;
        let engine = self.engine.clone();
        blocking(move || engine.send_paths(id, &paths)).await
    }

    /// Like `Send`, with one transfer for each device, in the same order.
    async fn send_many(
        &self,
        #[zbus(connection)] bus: &Connection,
        device_ids: Vec<String>,
        files: Vec<String>,
    ) -> fdo::Result<Vec<String>> {
        let ids = devices(&device_ids)?;
        let paths = local_paths(bus, &files).await?;
        let engine = self.engine.clone();
        blocking(move || engine.send_paths_many(&ids, &paths)).await
    }

    fn send_text(&self, device_id: &str, text: String) -> fdo::Result<String> {
        self.engine
            .send_text(device(device_id)?, text)
            .map_err(failed)
    }

    fn send_text_many(&self, device_ids: Vec<String>, text: String) -> fdo::Result<Vec<String>> {
        self.engine
            .send_text_many(&devices(&device_ids)?, text)
            .map_err(failed)
    }

    /// Shares copied text with all devices. `explicit` means that the user
    /// asked for it, so it is sent even while the shared clipboard is off.
    fn push_clipboard(&self, text: String, explicit: bool) -> fdo::Result<()> {
        if explicit {
            check_clipboard(&text)?;
        }
        self.engine
            .set_clipboard(text, None, explicit)
            .map_err(failed)
    }

    fn push_clipboard_to(&self, device_ids: Vec<String>, text: String) -> fdo::Result<()> {
        check_clipboard(&text)?;
        self.engine
            .set_clipboard(text, Some(devices(&device_ids)?), true)
            .map_err(failed)
    }

    /// Like `PushClipboard`, for a PNG or JPEG image.
    fn push_clipboard_image(&self, image: Vec<u8>, explicit: bool) -> fdo::Result<()> {
        self.engine
            .set_clipboard_image(image, None, explicit)
            .map_err(failed)
    }

    fn push_clipboard_image_to(&self, device_ids: Vec<String>, image: Vec<u8>) -> fdo::Result<()> {
        self.engine
            .set_clipboard_image(image, Some(devices(&device_ids)?), true)
            .map_err(failed)
    }

    /// Called by a shell that puts images from `ClipboardImageReceived` on the
    /// clipboard. Without one there is no use in receiving any.
    fn receive_clipboard_images(&self) -> fdo::Result<()> {
        system::set_marker(&system::takes_images(), true)
            .map_err(|e| fdo::Error::Failed(e.to_string()))?;
        self.engine
            .set_receivable(&[content::CLIPBOARD_IMAGE], true)
            .map_err(failed)
    }

    /// For a shell that cannot handle images: this service then shares and
    /// receives them itself, through the Wayland compositor.
    async fn use_wayland_clipboard(&self) -> fdo::Result<()> {
        let mut current = self.clipboard.lock().await;
        if current.as_ref().is_none_or(|c| !c.is_open()) {
            let clipboard = Arc::new(blocking(Clipboard::connect).await?);
            *current = Some(clipboard.clone());
            let engine = self.engine.clone();
            tokio::spawn(async move { clipboard.share(&engine).await });
        }
        self.receive_clipboard_images()
    }

    /// Sends the image on the Wayland clipboard to all devices, or to those
    /// given.
    async fn send_copied_image(&self, device_ids: Vec<String>) -> fdo::Result<()> {
        let ids = devices(&device_ids)?;
        let clipboard = self.clipboard.lock().await.clone();
        let clipboard =
            clipboard.ok_or_else(|| fdo::Error::Failed("The clipboard is unavailable".into()))?;
        let image = clipboard.image().await.map_err(failed)?;
        self.engine
            .set_clipboard_image(image, (!ids.is_empty()).then_some(ids), true)
            .map_err(failed)
    }

    /// The newest shared text, the device it was copied on, and when, in
    /// milliseconds since the Unix epoch.
    fn get_clipboard(&self) -> (String, String, u64) {
        self.engine
            .latest_clipboard()
            .map(|e| (e.item.text, e.peer_name, e.item.timestamp_ms))
            .unwrap_or_default()
    }

    /// Dismisses a notification on the device it came from.
    fn dismiss_notification(&self, device_id: String, notification_id: String) -> fdo::Result<()> {
        self.engine
            .dismiss_notification(device(&device_id)?, notification_id);
        Ok(())
    }

    fn cancel(&self, transfer: &str) {
        self.engine.cancel(transfer);
    }

    fn clear_finished(&self) {
        self.engine.clear_finished();
    }

    /// Returns the pairing link, and the same as a QR code: its width and one
    /// byte per module, 1 for dark.
    async fn start_pairing(&self) -> fdo::Result<(String, u32, Vec<u8>)> {
        let link = self.engine.start_pairing().await.map_err(failed)?;
        let (width, modules) = qr_modules(&link)?;
        Ok((link, width, modules))
    }

    async fn start_receiving(&self) -> fdo::Result<(String, String, u32, Vec<u8>)> {
        let (link, id) = self.engine.start_receiving().await.map_err(failed)?;
        let (width, modules) = qr_modules(&link)?;
        Ok((link, id, width, modules))
    }

    fn stop_receiving(&self, id: &str) {
        self.engine.stop_receiving(id);
    }

    async fn send_once(
        &self,
        #[zbus(connection)] bus: &Connection,
        link: String,
        files: Vec<String>,
        text: String,
    ) -> fdo::Result<String> {
        if files.is_empty() {
            return self
                .engine
                .send_once(&link, Vec::new(), Some(text))
                .map_err(failed);
        }
        if !text.is_empty() {
            return Err(fdo::Error::InvalidArgs(
                "Choose either files or text".into(),
            ));
        }
        let paths = local_paths(bus, &files).await?;
        let engine = self.engine.clone();
        blocking(move || engine.send_paths_once(&link, &paths)).await
    }

    fn get_relay(&self) -> String {
        self.engine.relay_url()
    }

    async fn set_relay(&self, url: &str) -> fdo::Result<()> {
        self.engine.set_relay_url(url).await.map_err(failed)
    }

    fn get_relay_warning(&self) -> String {
        self.engine.relay_warning().unwrap_or_default()
    }

    #[zbus(signal)]
    pub async fn relay_warning(emitter: &SignalEmitter<'_>, message: &str) -> zbus::Result<()>;

    fn stop_pairing(&self) {
        self.engine.stop_pairing();
    }

    /// Pairs with the device showing `link` and returns its name.
    async fn pair(&self, link: &str) -> fdo::Result<String> {
        self.engine.pair(link).await.map(|p| p.name).map_err(failed)
    }

    async fn unpair(&self, device_id: &str) -> fdo::Result<()> {
        self.engine.unpair(device(device_id)?).await;
        Ok(())
    }

    /// Leaves all paired devices. Returns false, with nothing changed, if
    /// none could be told. `anyway` leaves regardless.
    async fn leave(&self, anyway: bool) -> fdo::Result<bool> {
        self.engine.leave(anyway).await.map_err(failed)
    }

    fn get_notification_apps(
        &self,
        device_id: &str,
    ) -> fdo::Result<(bool, Vec<NotificationAppRow>)> {
        let filter = self
            .engine
            .notification_apps(device(device_id)?)
            .map_err(failed)?;
        let rows = filter
            .apps
            .into_iter()
            .map(|(id, (name, allowed))| (id, name, allowed))
            .collect();
        Ok((!filter.block_new, rows))
    }

    /// An empty app id sets the default and resets all overrides.
    fn set_notification_app(
        &self,
        device_id: &str,
        app_id: &str,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.engine
            .set_notification_app(
                device(device_id)?,
                (!app_id.is_empty()).then_some(app_id),
                enabled,
            )
            .map_err(failed)
    }

    fn get_device_features(&self, device_id: &str) -> fdo::Result<(bool, bool, bool)> {
        let f = self
            .engine
            .peer_features(device(device_id)?)
            .map_err(failed)?;
        Ok((f.clipboard, f.notifications, f.calls))
    }

    fn set_device_features(
        &self,
        device_id: &str,
        clipboard: bool,
        notifications: bool,
        calls: bool,
    ) -> fdo::Result<()> {
        let id = device(device_id)?;
        let features = Features {
            clipboard,
            notifications,
            calls,
            ..self.engine.peer_features(id).map_err(failed)?
        };
        self.engine.set_peer_features(id, features).map_err(failed)
    }

    // On its own, because an app from before this still calls the two above.
    fn get_device_media_controls(&self, device_id: &str) -> fdo::Result<bool> {
        let features = self.engine.peer_features(device(device_id)?);
        Ok(features.map_err(failed)?.media)
    }

    fn set_device_media_controls(&self, device_id: &str, enabled: bool) -> fdo::Result<()> {
        let id = device(device_id)?;
        let features = Features {
            media: enabled,
            ..self.engine.peer_features(id).map_err(failed)?
        };
        self.engine.set_peer_features(id, features).map_err(failed)
    }

    #[zbus(property)]
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    #[zbus(property)]
    fn device_name(&self) -> String {
        self.engine.name()
    }

    #[zbus(property)]
    fn set_device_name(&mut self, name: String) {
        self.engine.set_name(&name);
    }

    #[zbus(property)]
    fn download_folder(&self) -> String {
        self.engine.download_dir().to_string_lossy().into_owned()
    }

    #[zbus(property)]
    fn mesh_id(&self) -> String {
        self.engine.mesh_id().unwrap_or_default()
    }

    #[zbus(property)]
    fn clipboard_sync(&self) -> bool {
        self.engine.features().clipboard
    }

    #[zbus(property)]
    fn set_clipboard_sync(&mut self, enabled: bool) {
        self.engine.set_features(Features {
            clipboard: enabled,
            ..self.engine.features()
        });
    }

    #[zbus(property)]
    fn notification_sync(&self) -> bool {
        self.engine.features().notifications
    }

    #[zbus(property)]
    fn set_notification_sync(&mut self, enabled: bool) {
        self.engine.set_features(Features {
            notifications: enabled,
            ..self.engine.features()
        });
    }

    #[zbus(property)]
    fn call_alerts(&self) -> bool {
        self.engine.features().calls
    }

    #[zbus(property)]
    fn set_call_alerts(&mut self, enabled: bool) {
        self.engine.set_features(Features {
            calls: enabled,
            ..self.engine.features()
        });
    }

    /// Shows what plays on other devices, and lets them control the players here.
    #[zbus(property)]
    fn media_controls(&self) -> bool {
        self.engine.features().media
    }

    #[zbus(property)]
    fn set_media_controls(&mut self, enabled: bool) {
        self.engine.set_features(Features {
            media: enabled,
            ..self.engine.features()
        });
    }

    #[zbus(property)]
    fn mute_on_call(&self) -> bool {
        audio::is_mute_on_call_enabled()
    }

    #[zbus(property)]
    async fn set_mute_on_call(&mut self, enabled: bool) -> fdo::Result<()> {
        audio::set_mute_on_call_enabled(enabled).map_err(failed)?;
        if !enabled {
            self.muter.restore().await;
        }
        Ok(())
    }

    #[zbus(signal)]
    pub async fn devices_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn paired(emitter: &SignalEmitter<'_>, name: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn transfer_changed(emitter: &SignalEmitter<'_>, transfer: Dict) -> zbus::Result<()>;

    /// The user chose "Copy" on a received text. Only the shell may set the
    /// clipboard at any time, so the extension answers this.
    #[zbus(signal)]
    pub async fn copy_requested(emitter: &SignalEmitter<'_>, text: &str) -> zbus::Result<()>;

    /// Text was copied on another device.
    #[zbus(signal)]
    pub async fn clipboard_received(
        emitter: &SignalEmitter<'_>,
        device_id: &str,
        device_name: &str,
        text: &str,
        timestamp_ms: u64,
    ) -> zbus::Result<()>;

    /// An image was copied on another device. `path` is a PNG file that stays
    /// until something else arrives for the clipboard.
    #[zbus(signal)]
    pub async fn clipboard_image_received(
        emitter: &SignalEmitter<'_>,
        device_id: &str,
        device_name: &str,
        path: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn notification_received(
        emitter: &SignalEmitter<'_>,
        device_id: &str,
        device_name: &str,
        id: &str,
        app: &str,
        title: &str,
        text: &str,
    ) -> zbus::Result<()>;

    /// `phase` is "ringing" or "ended".
    #[zbus(signal)]
    pub async fn call_received(
        emitter: &SignalEmitter<'_>,
        device_id: &str,
        device_name: &str,
        caller: &str,
        app: &str,
        phase: &str,
    ) -> zbus::Result<()>;
}

pub fn kind(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Phone => "phone",
        DeviceKind::Tablet => "tablet",
        DeviceKind::Laptop => "laptop",
        DeviceKind::Desktop => "desktop",
    }
}

fn phase(phase: Phase) -> &'static str {
    match phase {
        Phase::Connecting => "connecting",
        Phase::Waiting => "waiting",
        Phase::Active => "active",
        Phase::Done => "done",
        Phase::Failed => "failed",
        Phase::Cancelled => "cancelled",
    }
}

pub fn call_phase(phase: CallPhase) -> &'static str {
    match phase {
        CallPhase::Ringing => "ringing",
        CallPhase::Talking => "talking",
        CallPhase::Ended => "ended",
    }
}

pub fn describe(t: &Transfer) -> Dict {
    let saved: Vec<String> = t
        .saved
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let fields: [(&str, Variant<'_>); 14] = [
        ("id", t.id.as_str().into()),
        ("device", t.peer.to_string().into()),
        ("device-name", t.peer_name.as_str().into()),
        ("incoming", (t.direction == Direction::Receive).into()),
        ("phase", phase(t.phase).into()),
        ("title", title(t).into()),
        ("text", t.text.clone().unwrap_or_default().into()),
        ("done", t.bytes_done.into()),
        ("total", t.bytes_total.into()),
        (
            "bytes-per-second",
            t.bytes_per_second.unwrap_or_default().into(),
        ),
        (
            "seconds-remaining",
            t.seconds_remaining.unwrap_or_default().into(),
        ),
        ("direct", t.direct.into()),
        ("saved", saved.into()),
        ("error", t.error.clone().unwrap_or_default().into()),
    ];
    fields
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_owned(),
                v.try_into().expect("plain values contain no descriptors"),
            )
        })
        .collect()
}

/// "photo.jpg", "3 files", "Text".
pub fn title(t: &Transfer) -> String {
    match (t.names.as_slice(), &t.text) {
        ([], Some(_)) => tr("Text").into(),
        ([one], _) => one.clone(),
        (many, _) => message("{0} files", &many.len().to_string()),
    }
}

fn to_path(file: &str) -> Option<PathBuf> {
    let Some(rest) = file.strip_prefix("file://") else {
        return file.starts_with('/').then(|| PathBuf::from(file));
    };
    let rest = &rest[rest.find('/')?..];
    let mut bytes = Vec::with_capacity(rest.len());
    let mut input = rest.bytes();
    while let Some(b) = input.next() {
        if b == b'%' {
            let hex = [input.next()?, input.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    Some(PathBuf::from(
        <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes),
    ))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::Path;

    use super::{document_path, resolve_fallback_bus_address, to_path};

    #[test]
    fn portal_files_and_directories_keep_their_host_paths() {
        let resolve = |path: &str| document_path(b"/mnt/Photos\0", Path::new(path));
        assert_eq!(resolve("Photos").unwrap(), Path::new("/mnt/Photos"));
        assert_eq!(
            resolve("Photos/A B.jpg").unwrap(),
            Path::new("/mnt/Photos/A B.jpg")
        );
        assert!(resolve("Another folder").is_none());
        assert!(resolve("Photos/../outside").is_none());
    }

    #[test]
    fn understands_file_addresses() {
        let path = |s: &str| to_path(s).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(path("file:///a/b%20c%C3%BC.txt").unwrap(), "/a/b cü.txt");
        assert_eq!(path("file://host/a").unwrap(), "/a");
        assert_eq!(path("/a/100%.txt").unwrap(), "/a/100%.txt");
        assert!(path("smb://nas/a").is_none());
        assert!(path("a.txt").is_none());
        assert!(path("file:///bad%2").is_none());
    }

    #[test]
    fn resolves_fallback_bus_only_when_env_is_unset_and_socket_exists() {
        let existing = Path::new("/proc/self");
        let missing = Path::new("/nonexistent/selo-test-bus");
        let empty = OsStr::new("");
        let set = OsStr::new("unix:path=/tmp/custom");

        assert_eq!(
            resolve_fallback_bus_address(None, None, existing).as_deref(),
            Some("unix:path=/proc/self")
        );
        assert_eq!(
            resolve_fallback_bus_address(Some(empty), Some(empty), existing).as_deref(),
            Some("unix:path=/proc/self")
        );
        assert!(resolve_fallback_bus_address(Some(set), None, existing).is_none());
        assert!(
            resolve_fallback_bus_address(None, Some(OsStr::new("/run/user/1")), existing).is_none()
        );
        assert!(resolve_fallback_bus_address(None, None, missing).is_none());
    }
}
