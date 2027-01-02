use crate::{
    bus::{self, DeviceRow, Dict, NotificationAppRow},
    daemon, service,
};
use anyhow::{Result, bail};
use futures_util::StreamExt;
use selo_commands::{
    Args, CliApp, CliApps, CliBattery, CliChanges, CliClient, CliDevice, CliError, CliEvent,
    CliFeatures, CliRing, CliSettings, CliTransfer, Command, Invitation, Parser,
};
use std::collections::HashMap;
use std::{cell::RefCell, process::ExitCode, time::Duration};
use tokio::{runtime::Runtime, sync::mpsc};
use zbus::{DBusError, fdo, proxy};

#[proxy(
    interface = "io.github.fariszr.Selo1",
    default_service = "io.github.fariszr.Selo",
    default_path = "/io/github/fariszr/Selo"
)]
trait Selo {
    fn list_devices(&self) -> zbus::Result<Vec<DeviceRow>>;
    fn list_transfers(&self) -> zbus::Result<Vec<Dict>>;
    fn device_last_seen(&self) -> zbus::Result<HashMap<String, u64>>;
    fn device_version_notes(&self) -> zbus::Result<HashMap<String, String>>;
    fn device_batteries(&self) -> zbus::Result<HashMap<String, (u8, bool)>>;
    fn ring(&self, device_id: &str, on: bool) -> zbus::Result<()>;
    fn device_rings(&self) -> zbus::Result<HashMap<String, (bool, bool, String)>>;
    fn send_many(&self, devices: &[&str], files: &[String]) -> zbus::Result<Vec<String>>;
    fn send_text_many(&self, devices: &[&str], text: &str) -> zbus::Result<Vec<String>>;
    fn push_clipboard(&self, text: &str, explicit: bool) -> zbus::Result<()>;
    fn push_clipboard_to(&self, devices: &[&str], text: &str) -> zbus::Result<()>;
    fn get_clipboard(&self) -> zbus::Result<(String, String, u64)>;
    fn cancel(&self, transfer: &str) -> zbus::Result<()>;
    fn start_receiving(&self) -> zbus::Result<(String, String, u32, Vec<u8>)>;
    fn stop_receiving(&self, id: &str) -> zbus::Result<()>;
    fn send_once(&self, link: &str, files: &[String], text: &str) -> zbus::Result<String>;
    fn get_relay(&self) -> zbus::Result<String>;
    fn set_relay(&self, url: &str) -> zbus::Result<()>;
    fn get_relay_warning(&self) -> zbus::Result<String>;
    #[zbus(signal)]
    fn relay_warning(&self, message: String) -> zbus::Result<()>;
    fn start_pairing(&self) -> zbus::Result<(String, u32, Vec<u8>)>;
    fn stop_pairing(&self) -> zbus::Result<()>;
    fn pair(&self, link: &str) -> zbus::Result<String>;
    fn unpair(&self, device: &str) -> zbus::Result<()>;
    fn leave(&self, anyway: bool) -> zbus::Result<bool>;
    fn get_notification_apps(
        &self,
        device_id: &str,
    ) -> zbus::Result<(bool, Vec<NotificationAppRow>)>;
    fn set_notification_app(
        &self,
        device_id: &str,
        app_id: &str,
        enabled: bool,
    ) -> zbus::Result<()>;
    fn get_device_features(&self, device_id: &str) -> zbus::Result<(bool, bool, bool)>;
    fn set_device_features(
        &self,
        device_id: &str,
        clipboard: bool,
        notifications: bool,
        calls: bool,
    ) -> zbus::Result<()>;
    fn get_device_media_controls(&self, device_id: &str) -> zbus::Result<bool>;
    fn set_device_media_controls(&self, device_id: &str, enabled: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn device_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_device_name(&self, name: &str) -> zbus::Result<()>;
    #[zbus(property)]
    fn download_folder(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn clipboard_sync(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_clipboard_sync(&self, enabled: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn notification_sync(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_notification_sync(&self, enabled: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn call_alerts(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_call_alerts(&self, enabled: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn media_controls(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_media_controls(&self, enabled: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn mute_on_call(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_mute_on_call(&self, enabled: bool) -> zbus::Result<()>;
    #[zbus(signal)]
    fn devices_changed(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn paired(&self, name: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn transfer_changed(&self, transfer: Dict) -> zbus::Result<()>;
}

pub fn main() -> ExitCode {
    let args = Args::parse();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,iroh=error,selo=info,selo_engine=info".into()),
        )
        .with_writer(std::io::stderr)
        .without_time()
        .init();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the async runtime starts");

    match run(&runtime, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", describe(&error));
            ExitCode::FAILURE
        }
    }
}

fn describe(error: &anyhow::Error) -> String {
    match error.downcast_ref::<zbus::Error>() {
        Some(zbus::Error::MethodError(_, Some(text), _)) => text.clone(),
        Some(zbus::Error::FDO(e)) => e.description().unwrap_or_default().to_owned(),
        _ => format!("{error:#}"),
    }
}

fn run(runtime: &Runtime, args: Args) -> Result<()> {
    args.validate()?;
    match args.command {
        Command::Daemon => return runtime.block_on(daemon::run()),
        Command::Service { action } => return runtime.block_on(service::run(action)),
        _ => {}
    }
    let (tx, events) = mpsc::channel(64);
    let proxy = runtime.block_on(connect(&args, tx))?;
    let client = Linux {
        runtime,
        proxy,
        events: RefCell::new(events),
    };
    let result = selo_commands::run(args, &client)?;
    if !result.is_empty() {
        println!("{result}");
    }
    Ok(())
}

async fn connect(args: &Args, tx: mpsc::Sender<CliEvent>) -> Result<SeloProxy<'static>> {
    let bus = bus::session_connection().await?;
    if service::is_disabled() {
        let dbus = zbus::fdo::DBusProxy::new(&bus).await?;
        let owned = dbus.name_has_owner(bus::NAME.try_into()?).await?;
        if !owned {
            bail!(
                "The Selo background service is disabled. Run `selo service enable` to start it."
            );
        }
    }
    // A config command reads back the values it just wrote. Property change
    // signals can reach the local cache after that read.
    let selo = SeloProxy::builder(&bus)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    if let Ok(warning) = selo.get_relay_warning().await
        && !warning.is_empty()
    {
        eprintln!("{warning}");
    }
    let mut warnings = selo.receive_relay_warning().await?;
    tokio::spawn(async move {
        while let Some(signal) = warnings.next().await {
            if let Ok(args) = signal.args() {
                eprintln!("{}", args.message);
            }
        }
    });
    if args.watches_transfers() {
        let mut changes = selo.receive_transfer_changed().await?;
        tokio::spawn(async move {
            while let Some(signal) = changes.next().await {
                let Ok(args) = signal.args() else { continue };
                let event = CliEvent::Transfer(transfer(&args.transfer));
                if tx.send(event).await.is_err() {
                    break;
                }
            }
        });
    } else if matches!(args.command, Command::Ring { .. }) {
        let mut changes = selo.receive_devices_changed().await?;
        tokio::spawn(async move {
            while changes.next().await.is_some() && tx.send(CliEvent::Devices).await.is_ok() {}
        });
    } else if matches!(args.command, Command::Pair { link: None }) {
        let mut paired = selo.receive_paired().await?;
        tokio::spawn(async move {
            if let Some(signal) = paired.next().await
                && let Ok(args) = signal.args()
            {
                let _ = tx.send(CliEvent::Paired(args.name.to_owned())).await;
            }
        });
    }
    Ok(selo)
}

fn transfer(t: &Dict) -> CliTransfer {
    let field = |key: &str| {
        t.get(key)
            .and_then(|v| <&str>::try_from(v).ok())
            .unwrap_or_default()
            .to_owned()
    };
    let number = |key: &str| {
        t.get(key)
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or_default()
    };
    CliTransfer {
        id: field("id"),
        device_id: field("device"),
        device_name: field("device-name"),
        phase: field("phase"),
        incoming: t
            .get("incoming")
            .and_then(|v| bool::try_from(v).ok())
            .unwrap_or(false),
        bytes_done: number("done"),
        bytes_total: number("total"),
        bytes_per_second: Some(number("bytes-per-second")).filter(|v| *v > 0),
        seconds_remaining: Some(number("seconds-remaining")).filter(|v| *v > 0),
        title: field("title"),
        error: field("error"),
        text: Some(field("text")),
    }
}

struct Linux<'a> {
    runtime: &'a Runtime,
    proxy: SeloProxy<'static>,
    events: RefCell<mpsc::Receiver<CliEvent>>,
}

impl Linux<'_> {
    fn call<T>(&self, future: impl Future<Output = zbus::Result<T>>) -> Result<T, CliError> {
        self.runtime
            .block_on(future)
            .map_err(|e| CliError::Message(describe(&e.into())))
    }

    /// The service may still be the one from before an update.
    fn known<T>(
        &self,
        future: impl Future<Output = zbus::Result<T>>,
    ) -> Result<Option<T>, CliError> {
        self.call(async {
            match future.await {
                Ok(value) => Ok(Some(value)),
                Err(e) => match fdo::Error::from(e) {
                    fdo::Error::UnknownMethod(_) | fdo::Error::UnknownProperty(_) => Ok(None),
                    e => Err(e.into()),
                },
            }
        })
    }
}

impl CliClient for Linux<'_> {
    fn devices(&self) -> Result<Vec<CliDevice>, CliError> {
        let devices = self.call(self.proxy.list_devices())?;
        // Older services do not implement all of these.
        let mut notes = self
            .call(self.proxy.device_version_notes())
            .unwrap_or_default();
        let mut seen = self.call(self.proxy.device_last_seen()).unwrap_or_default();
        let mut batteries = self.call(self.proxy.device_batteries()).unwrap_or_default();
        let mut rings = self.call(self.proxy.device_rings()).unwrap_or_default();
        Ok(devices
            .into_iter()
            .map(|(id, name, kind, connected, receives)| CliDevice {
                last_seen_ms: seen.remove(&id),
                version_note: notes.remove(&id).unwrap_or_default(),
                receives,
                battery: batteries
                    .remove(&id)
                    .map(|(percent, charging)| CliBattery { percent, charging }),
                ring: rings
                    .remove(&id)
                    .filter(|(_, _, note)| !note.is_empty())
                    .map(|(on, failed, note)| CliRing { on, failed, note }),
                id,
                name,
                kind,
                connected,
            })
            .collect())
    }
    fn transfers(&self) -> Result<Vec<CliTransfer>, CliError> {
        Ok(self
            .call(self.proxy.list_transfers())?
            .iter()
            .map(transfer)
            .collect())
    }
    fn send(
        &self,
        ids: Vec<String>,
        paths: Vec<String>,
        text: String,
        link: Option<String>,
    ) -> Result<Vec<String>, CliError> {
        if let Some(link) = link {
            return Ok(vec![self.call(self.proxy.send_once(&link, &paths, &text))?]);
        }
        let recipients: Vec<_> = ids.iter().map(String::as_str).collect();
        if paths.is_empty() {
            self.call(self.proxy.send_text_many(&recipients, &text))
        } else {
            self.call(self.proxy.send_many(&recipients, &paths))
        }
    }
    fn cancel(&self, id: String) -> Result<(), CliError> {
        self.call(self.proxy.cancel(&id))
    }
    fn ring(&self, id: String, on: bool) -> Result<(), CliError> {
        self.call(self.proxy.ring(&id, on))
    }
    fn clipboard(&self) -> Result<Option<String>, CliError> {
        Ok(Some(self.call(self.proxy.get_clipboard())?.0))
    }
    fn push_clipboard(
        &self,
        text: String,
        ids: Vec<String>,
        everyone: bool,
    ) -> Result<(), CliError> {
        if everyone {
            return self.call(self.proxy.push_clipboard(&text, true));
        }
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        self.call(self.proxy.push_clipboard_to(&ids, &text))
    }
    fn settings(&self, device: Option<String>) -> Result<CliSettings, CliError> {
        let p = &self.proxy;
        if let Some(id) = device {
            let (clipboard, notifications, calls) = self.call(p.get_device_features(&id))?;
            let media = self.known(p.get_device_media_controls(&id))?;
            let name = self
                .devices()?
                .into_iter()
                .find(|d| d.id == id)
                .map(|d| d.name)
                .unwrap_or(id);
            return Ok(CliSettings {
                name,
                relay: String::new(),
                folder: String::new(),
                features: CliFeatures {
                    clipboard,
                    notifications,
                    calls,
                    media,
                },
                mute_on_call: None,
            });
        }
        Ok(CliSettings {
            name: self.call(p.device_name())?,
            relay: self.call(p.get_relay())?,
            folder: self.call(p.download_folder())?,
            features: CliFeatures {
                clipboard: self.call(p.clipboard_sync())?,
                notifications: self.call(p.notification_sync())?,
                calls: self.call(p.call_alerts())?,
                media: self.known(p.media_controls())?,
            },
            mute_on_call: Some(self.call(p.mute_on_call())?),
        })
    }
    fn configure(
        &self,
        device: Option<String>,
        name: Option<String>,
        relay: Option<String>,
        features: Option<CliChanges>,
        mute: Option<bool>,
    ) -> Result<(), CliError> {
        let p = &self.proxy;
        let media = features.as_ref().is_some_and(|f| f.media.is_some());
        if media && self.known(p.media_controls())?.is_none() {
            return Err(CliError::Message(
                "The running service is too old for media controls. Restart it with \
                 systemctl --user restart selo.service"
                    .into(),
            ));
        }
        if let Some(url) = relay {
            self.call(p.set_relay(&url))?
        }
        if let Some(name) = name {
            self.call(p.set_device_name(&name))?
        }
        if let Some(f) = features {
            if let Some(id) = device {
                if let Some(value) = f.media {
                    self.call(p.set_device_media_controls(&id, value))?;
                }
                // The other switches of a device share one method.
                let (clipboard, notifications, calls) = self.call(p.get_device_features(&id))?;
                self.call(p.set_device_features(
                    &id,
                    f.clipboard.unwrap_or(clipboard),
                    f.notifications.unwrap_or(notifications),
                    f.calls.unwrap_or(calls),
                ))?;
            } else {
                if let Some(value) = f.clipboard {
                    self.call(p.set_clipboard_sync(value))?;
                }
                if let Some(value) = f.notifications {
                    self.call(p.set_notification_sync(value))?;
                }
                if let Some(value) = f.calls {
                    self.call(p.set_call_alerts(value))?;
                }
                if let Some(value) = f.media {
                    self.call(p.set_media_controls(value))?;
                }
            }
        }
        if let Some(mute) = mute {
            self.call(p.set_mute_on_call(mute))?
        }
        Ok(())
    }
    fn apps(&self, id: String) -> Result<CliApps, CliError> {
        let (allow_new, rows) = self.call(self.proxy.get_notification_apps(&id))?;
        Ok(CliApps {
            allow_new,
            apps: rows
                .into_iter()
                .map(|(id, name, enabled)| CliApp { id, name, enabled })
                .collect(),
        })
    }
    fn filter(&self, id: String, app: Option<String>, enabled: bool) -> Result<(), CliError> {
        self.call(
            self.proxy
                .set_notification_app(&id, app.as_deref().unwrap_or_default(), enabled),
        )
    }
    fn pair(&self, link: String) -> Result<String, CliError> {
        self.call(self.proxy.pair(&link))
    }
    fn unpair(&self, id: String) -> Result<(), CliError> {
        self.call(self.proxy.unpair(&id))
    }
    fn leave(&self, anyway: bool) -> Result<bool, CliError> {
        self.call(self.proxy.leave(anyway))
    }
    fn start_pairing(&self) -> Result<String, CliError> {
        Ok(self.call(self.proxy.start_pairing())?.0)
    }
    fn stop_pairing(&self) -> Result<(), CliError> {
        self.call(self.proxy.stop_pairing())
    }
    fn receive(&self) -> Result<Invitation, CliError> {
        let (link, id, ..) = self.call(self.proxy.start_receiving())?;
        Ok(Invitation { link, id })
    }
    fn stop_receiving(&self, id: String) -> Result<(), CliError> {
        self.call(self.proxy.stop_receiving(&id))
    }
    fn next_event(&self, timeout_ms: Option<u64>) -> Result<CliEvent, CliError> {
        let mut events = self.events.borrow_mut();
        self.runtime.block_on(async {
            tokio::select!{
                event=events.recv()=>event.ok_or_else(||CliError::Message("The Selo service stopped.".into())),
                _=tokio::signal::ctrl_c()=>Ok(CliEvent::Interrupted),
                _=tokio::time::sleep(Duration::from_millis(timeout_ms.unwrap_or_default())),if timeout_ms.is_some()=>Ok(CliEvent::Timeout),
            }
        })
    }
}
