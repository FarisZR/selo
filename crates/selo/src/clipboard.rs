//! Copied images on Linux. GNOME's extension reads and sets them itself. On
//! KDE a panel widget only gets text from Plasma's clipboard service, so this
//! talks to the compositor, through the protocol for clipboard managers.

use std::{
    env,
    fs::{File, OpenOptions},
    io::{BufReader, BufWriter, Write},
    os::{
        fd::AsFd,
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use image::{
    DynamicImage, ImageDecoder, Limits,
    codecs::{
        jpeg::JpegDecoder,
        png::{CompressionType, FilterType, PngEncoder},
    },
};
use selo_engine::{Engine, content, read_clipboard_image};
use tokio::{io::AsyncReadExt, net::unix::pipe, sync::watch, time::timeout};
use tracing::warn;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
    },
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::{self, ExtDataControlOfferV1},
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

const PNG: &str = "image/png";
const JPEG: &str = "image/jpeg";
/// Marks what Selo put on the clipboard, which is no news to other devices.
const OURS: &str = "application/x-selo";
/// Password managers mark what they copy with this type.
const SECRET: &str = "x-kde-passwordManagerHint";
/// Copying often happens in bursts; only the last one matters.
const DELAY: Duration = Duration::from_millis(100);
/// For the program that has the image to hand it over.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// What a program offers to paste.
#[derive(Clone)]
struct Copied {
    offer: ExtDataControlOfferV1,
    types: Vec<String>,
}

type Types = Mutex<Vec<String>>;
type Images = Arc<Vec<(&'static str, Vec<u8>)>>;

struct Events(watch::Sender<Option<Copied>>);

pub struct Clipboard {
    conn: Connection,
    queue: QueueHandle<Events>,
    manager: ExtDataControlManagerV1,
    device: ExtDataControlDeviceV1,
    copied: watch::Receiver<Option<Copied>>,
}

impl Clipboard {
    pub fn connect() -> Result<Self> {
        let conn = match Connection::connect_to_env() {
            Ok(conn) => conn,
            // This service can start before the desktop that it is for.
            Err(_) => {
                let dir = env::var_os("XDG_RUNTIME_DIR").context("no Wayland session")?;
                let socket = PathBuf::from(dir).join("wayland-0");
                Connection::from_socket(UnixStream::connect(socket)?)?
            }
        };
        let (globals, mut queue) = registry_queue_init::<Events>(&conn)?;
        let handle = queue.handle();
        let manager: ExtDataControlManagerV1 = globals.bind(&handle, 1..=1, ())?;
        let seat: WlSeat = globals.bind(&handle, 1..=1, ())?;
        let device = manager.get_data_device(&seat, &handle, ());
        let (sender, mut copied) = watch::channel(None);
        let mut events = Events(sender);
        // Whatever was copied before is not news.
        queue.roundtrip(&mut events)?;
        copied.mark_unchanged();
        // Sleeps until something is copied, and ends with the session.
        thread::spawn(move || while queue.blocking_dispatch(&mut events).is_ok() {});
        Ok(Self {
            conn,
            queue: handle,
            manager,
            device,
            copied,
        })
    }

    pub fn is_open(&self) -> bool {
        self.copied.has_changed().is_ok()
    }

    /// Shares every image that is copied until the session ends.
    pub async fn share(&self, engine: &Engine) {
        let mut copied = self.copied.clone();
        while copied.changed().await.is_ok() {
            tokio::time::sleep(DELAY).await;
            let Some(item) = copied.borrow_and_update().clone() else {
                continue;
            };
            if let Err(e) = self.share_one(engine, &item).await {
                warn!("could not share a copied image: {e:#}");
            }
        }
    }

    async fn share_one(&self, engine: &Engine, item: &Copied) -> Result<()> {
        let has = |name: &str| item.types.iter().any(|t| t == name);
        // Preparing an image can be a lot of work for the program that has it.
        let wanted = engine.features().clipboard
            && engine
                .peers()
                .iter()
                .any(|p| p.share.clipboard && p.receives.contains(content::CLIPBOARD_IMAGE));
        if !wanted || has(OURS) || has(SECRET) || item.image_type().is_none() {
            return Ok(());
        }
        // Text goes first, and the widget shares it. Browsers add the address
        // of the picture, though.
        if let Some(plain) = item.types.iter().find(|t| t.starts_with("text/plain")) {
            let text = self.read(item, plain, 8192).await?;
            if !is_address(&text) {
                return Ok(());
            }
        }
        engine.set_clipboard_image(self.read_image(item).await?, None, false)
    }

    /// The image on the clipboard, for sending it by hand.
    pub async fn image(&self) -> Result<Vec<u8>> {
        let item = self.copied.borrow().clone();
        self.read_image(&item.context("The clipboard is empty")?)
            .await
    }

    async fn read_image(&self, item: &Copied) -> Result<Vec<u8>> {
        let name = item.image_type().context("The clipboard has no image")?;
        let limit = selo_engine::MAX_CLIPBOARD_IMAGE;
        self.read(item, name, limit).await
    }

    /// Stops just past `limit`, so that the engine can tell it is too large.
    async fn read(&self, item: &Copied, name: &str, limit: usize) -> Result<Vec<u8>> {
        let (reader, writer) = std::io::pipe()?;
        item.offer.receive(name.into(), writer.as_fd());
        self.conn.flush()?;
        drop(writer);
        let mut bytes = Vec::new();
        let mut reader = pipe::Receiver::from_owned_fd(reader.into())?.take(limit as u64 + 1);
        timeout(READ_TIMEOUT, reader.read_to_end(&mut bytes))
            .await
            .context("no answer from the program that has it")??;
        Ok(bytes)
    }

    /// Puts an image on the clipboard, in every form given.
    fn set(&self, images: Vec<(&'static str, Vec<u8>)>) -> Result<()> {
        let names: Vec<_> = images.iter().map(|(name, _)| *name).collect();
        let source = self
            .manager
            .create_data_source(&self.queue, Images::new(images));
        for name in names.into_iter().chain([OURS]) {
            source.offer(name.into());
        }
        self.device.set_selection(Some(&source));
        Ok(self.conn.flush()?)
    }

    /// Puts a received image on the clipboard. `png` is the same one if it
    /// arrived as a JPEG.
    pub fn show(&self, received: &Path, png: &Path) -> Result<()> {
        let mut images = vec![(PNG, read_clipboard_image(png)?)];
        if received != png {
            images.push((JPEG, read_clipboard_image(received)?));
        }
        self.set(images)
    }
}

impl Copied {
    fn image_type(&self) -> Option<&'static str> {
        [PNG, JPEG]
            .into_iter()
            .find(|name| self.types.iter().any(|t| t == name))
    }
}

fn is_address(text: &[u8]) -> bool {
    let text = text.trim_ascii();
    ["http://", "https://", "file://", "data:"]
        .iter()
        .any(|start| text.starts_with(start.as_bytes()))
        && !text.iter().any(u8::is_ascii_whitespace)
}

/// Many programs only paste PNG. Returns the path of the image in that form,
/// next to the one received, where the engine removes both in time.
pub fn as_png(received: &Path) -> Result<PathBuf> {
    if received.extension().is_some_and(|e| e == "png") {
        return Ok(received.into());
    }
    let mut decoder = JpegDecoder::new(BufReader::new(File::open(received)?))?;
    // Small files can hold huge images.
    Limits::default().reserve(decoder.total_bytes())?;
    let orientation = decoder.orientation()?;
    let colors = decoder.icc_profile()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let path = received.with_extension("png");
    let mut options = OpenOptions::new();
    let mut file = BufWriter::new(
        options
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?,
    );
    let mut png =
        PngEncoder::new_with_quality(&mut file, CompressionType::Fast, FilterType::Adaptive);
    if let Some(colors) = colors {
        image::ImageEncoder::set_icc_profile(&mut png, colors)?;
    }
    image.write_with_encoder(png)?;
    file.flush()?;
    if !received.exists() {
        std::fs::remove_file(&path)?;
        bail!("something newer arrived");
    }
    Ok(path)
}

impl Dispatch<ExtDataControlDeviceV1, ()> for Events {
    fn event(
        state: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::Selection { id } => {
                let copied = id.map(|offer| {
                    let types = offer.data::<Types>().expect("set below");
                    let types = std::mem::take(&mut *types.lock().unwrap());
                    Copied { offer, types }
                });
                if let Some(old) = state.0.send_replace(copied) {
                    old.offer.destroy();
                }
            }
            ext_data_control_device_v1::Event::PrimarySelection { id: Some(offer) } => {
                offer.destroy();
            }
            _ => {}
        }
    }

    event_created_child!(Events, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, Types::default()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, Types> for Events {
    fn event(
        _: &mut Self,
        _: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        types: &Types,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            types.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, Images> for Events {
    fn event(
        _: &mut Self,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        images: &Images,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                let images = images.clone();
                // Whoever pastes may be slow to read.
                thread::spawn(move || {
                    if let Some((_, bytes)) = images.iter().find(|(name, _)| *name == mime_type) {
                        let _ = File::from(fd).write_all(bytes);
                    }
                });
            }
            ext_data_control_source_v1::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}

// Nothing to do for these, but the crate asks for each.
impl Dispatch<WlRegistry, GlobalListContents> for Events {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
wayland_client::delegate_noop!(Events: ignore WlSeat);
wayland_client::delegate_noop!(Events: ExtDataControlManagerV1);
