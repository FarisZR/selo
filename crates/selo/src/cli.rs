use std::{
    collections::{HashMap, HashSet},
    io::{IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use futures_util::StreamExt;
use zbus::{DBusError, proxy};

use crate::{
    bus::{self, DeviceRow, Dict, NotificationAppRow},
    daemon, service,
};

#[proxy(
    interface = "io.github.fariszr.Selo1",
    default_service = "io.github.fariszr.Selo",
    default_path = "/io/github/fariszr/Selo"
)]
trait Selo {
    fn list_devices(&self) -> zbus::Result<Vec<DeviceRow>>;
    fn device_version_notes(&self) -> zbus::Result<HashMap<String, String>>;
    fn send(&self, device: &str, files: &[String]) -> zbus::Result<String>;
    fn send_text(&self, device: &str, text: &str) -> zbus::Result<String>;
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
    fn mute_on_call(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_mute_on_call(&self, enabled: bool) -> zbus::Result<()>;
    #[zbus(signal)]
    fn paired(&self, name: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn transfer_changed(&self, transfer: Dict) -> zbus::Result<()>;
}

/// Send files to your paired devices.
#[derive(Parser)]
#[command(name = "selo", version)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Send files and folders
    Send {
        #[command(flatten)]
        to: Targets,
        /// Return at once and deliver in the background
        #[arg(short, long)]
        background: bool,
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Send text or a link; reads standard input when none is given
    Text {
        #[command(flatten)]
        to: Targets,
        text: Option<String>,
    },
    /// Copy text to the clipboard of your devices, or print the last shared one
    Clip {
        /// Name of a device, instead of all of them; can be repeated
        #[arg(short, long)]
        device: Vec<String>,
        /// Copy to all paired devices, which is the default
        #[arg(long, conflicts_with = "device")]
        all: bool,
        text: Option<String>,
    },
    /// Show or change settings for this device
    Config {
        /// Configure what this computer shares with a specific device
        #[arg(short, long)]
        device: Option<String>,
        /// Use an HTTPS iroh relay address or "default" for the public relays
        #[arg(long, conflicts_with = "device")]
        relay: Option<String>,
        /// Name shown to your other devices
        #[arg(long)]
        name: Option<String>,
        /// Sync copied text
        #[arg(long)]
        clipboard: Option<Switch>,
        /// Show notifications from paired phones
        #[arg(long)]
        notifications: Option<Switch>,
        /// Show incoming calls from paired phones
        #[arg(long)]
        calls: Option<Switch>,
        /// Mute this computer while a paired phone rings
        #[arg(long)]
        mute_on_call: Option<Switch>,
    },
    /// List or change the apps whose notifications appear on this computer
    Notifications {
        /// Device sending the notifications
        #[arg(short, long)]
        device: Option<String>,
        /// App identifier from the list
        #[arg(long, requires = "state", conflicts_with = "all")]
        app: Option<String>,
        /// Change all apps, including new ones
        #[arg(long, requires = "state")]
        all: bool,
        /// Allow or block notifications
        state: Option<Switch>,
    },
    /// Show a QR code and link to receive one transfer without pairing
    Receive,
    /// Send files or text to a one-time transfer link
    SendOnce {
        link: String,
        #[arg(conflicts_with = "text")]
        files: Vec<PathBuf>,
        /// Send text, or pipe it on standard input if no files are given
        #[arg(long)]
        text: Option<String>,
    },
    /// List paired devices
    Devices,
    /// Show a code for another device, or pair with the link it shows
    Pair { link: Option<String> },
    /// Forget a device
    Unpair { device: String },
    /// Manage the Selo background service
    Service {
        #[command(subcommand)]
        action: service::Action,
    },
    /// Run the background service (normally started for you)
    Daemon,
}

#[derive(clap::Args)]
struct Targets {
    /// Name of a device; not needed when only one is paired, can be repeated
    #[arg(short, long)]
    device: Vec<String>,
    /// Send to all paired devices
    #[arg(long, conflicts_with = "device")]
    all: bool,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Switch {
    On,
    Off,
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
    match runtime.block_on(run(args.command)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let text = match e.downcast_ref::<zbus::Error>() {
                // The daemon's own words, without the D-Bus error name.
                Some(zbus::Error::MethodError(_, Some(text), _)) => text.clone(),
                Some(zbus::Error::FDO(e)) => e.description().unwrap_or_default().to_owned(),
                _ => format!("{e:#}"),
            };
            eprintln!("{text}");
            ExitCode::FAILURE
        }
    }
}

async fn run(command: Command) -> Result<()> {
    match command {
        Command::Daemon => return daemon::run().await,
        Command::Service { action } => return service::run(action).await,
        _ => {}
    }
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
    let selo = SeloProxy::new(&bus).await?;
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
    match command {
        Command::Daemon | Command::Service { .. } => unreachable!(),
        Command::Send {
            to,
            background,
            files,
        } => {
            let targets = pick_many(&selo, to).await?;
            let files = files
                .iter()
                .map(|f| {
                    let path = std::path::absolute(f)?;
                    let path = path.into_os_string().into_string();
                    path.map_err(|_| anyhow::anyhow!("{} has an unreadable name", f.display()))
                })
                .collect::<Result<Vec<_>>>()?;
            // Subscribed first, so that a fast transfer is not missed.
            let changes = selo.receive_transfer_changed().await?;
            let transfers = match targets.as_slice() {
                [(id, _)] => vec![selo.send(id, &files).await?],
                many => selo.send_many(&ids(many), &files).await?,
            };
            if background {
                return Ok(());
            }
            follow_all(changes, transfers, targets).await
        }
        Command::Text { to, text } => {
            let targets = pick_many(&selo, to).await?;
            let text = text_or_stdin(text)?;
            let changes = selo.receive_transfer_changed().await?;
            let transfers = match targets.as_slice() {
                [(id, _)] => vec![selo.send_text(id, &text).await?],
                many => selo.send_text_many(&ids(many), &text).await?,
            };
            follow_all(changes, transfers, targets).await
        }
        Command::Clip { device, all, text } => {
            if text.is_none() && std::io::stdin().is_terminal() {
                if all || !device.is_empty() {
                    bail!("Add the text to send, or pipe it in");
                }
                let (text, ..) = selo.get_clipboard().await?;
                if text.is_empty() {
                    println!("No clipboard received yet");
                } else {
                    println!("{text}");
                }
                return Ok(());
            }
            let everyone = device.is_empty();
            let to = Targets {
                device,
                all: everyone,
            };
            let targets = pick_many(&selo, to).await?;
            let text = text_or_stdin(text)?;
            if everyone {
                selo.push_clipboard(&text, true).await?;
            } else {
                selo.push_clipboard_to(&ids(&targets), &text).await?;
            }
            println!("Clipboard sent");
            Ok(())
        }
        Command::Config {
            relay,
            device,
            name,
            clipboard,
            notifications,
            calls,
            mute_on_call,
        } => {
            let state = |on| if on { "on" } else { "off" };
            if let Some(dev) = device {
                if name.is_some() || mute_on_call.is_some() {
                    bail!("--name and --mute-on-call apply to this computer, not to --device");
                }
                let (id, label) = pick(&selo, Some(dev)).await?;
                let (mut clip, mut note, mut call) = selo.get_device_features(&id).await?;
                let changed = clipboard.is_some() || notifications.is_some() || calls.is_some();
                if let Some(s) = clipboard {
                    clip = s == Switch::On;
                }
                if let Some(s) = notifications {
                    note = s == Switch::On;
                }
                if let Some(s) = calls {
                    call = s == Switch::On;
                }
                if changed {
                    selo.set_device_features(&id, clip, note, call).await?;
                }
                println!("Sharing with {label}:");
                println!("Clipboard: {}", state(clip));
                println!("Notifications: {}", state(note));
                println!("Calls: {}", state(call));
                return Ok(());
            }
            if let Some(url) = relay {
                selo.set_relay(if url == "default" { "" } else { &url })
                    .await?;
            }
            if let Some(name) = name {
                selo.set_device_name(&name).await?;
            }
            if let Some(s) = clipboard {
                selo.set_clipboard_sync(s == Switch::On).await?;
            }
            if let Some(s) = notifications {
                selo.set_notification_sync(s == Switch::On).await?;
            }
            if let Some(s) = calls {
                selo.set_call_alerts(s == Switch::On).await?;
            }
            if let Some(s) = mute_on_call {
                selo.set_mute_on_call(s == Switch::On).await?;
            }
            println!("Device: {}", selo.device_name().await?);
            println!("Download folder: {}", selo.download_folder().await?);
            let relay = selo.get_relay().await?;
            println!(
                "Relay: {}",
                if relay.is_empty() { "default" } else { &relay }
            );
            println!("Clipboard: {}", state(selo.clipboard_sync().await?));
            println!("Notifications: {}", state(selo.notification_sync().await?));
            println!("Calls: {}", state(selo.call_alerts().await?));
            println!("Mute on calls: {}", state(selo.mute_on_call().await?));
            Ok(())
        }
        Command::Notifications {
            device,
            app,
            all,
            state,
        } => {
            let (id, label) = pick(&selo, device).await?;
            if let Some(state) = state {
                let app_id = if all {
                    ""
                } else {
                    app.as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| anyhow::anyhow!("Choose --app <ID> or --all"))?
                };
                selo.set_notification_app(&id, app_id, state == Switch::On)
                    .await?;
            }
            let (default, apps) = selo.get_notification_apps(&id).await?;
            let status = |allowed| if allowed { "on" } else { "off" };
            println!("Notifications from {label}");
            println!("New apps: {}", status(default));
            for (id, name, allowed) in apps {
                println!("{}  {id}  {name}", status(allowed));
            }
            Ok(())
        }
        Command::Receive => {
            let changes = selo.receive_transfer_changed().await?;
            let (link, id, width, modules) = selo.start_receiving().await?;
            print_code(width as usize, &modules);
            println!("One transfer only. Share privately. Expires in 10 minutes.\n{link}");
            let result = tokio::select! {
                result = follow(changes, &id, "Guest", true) => result,
                _ = tokio::signal::ctrl_c() => Ok(()),
            };
            selo.stop_receiving(&id).await?;
            result
        }
        Command::SendOnce { link, files, text } => {
            let paths = files
                .iter()
                .map(|p| {
                    std::path::absolute(p)?
                        .into_os_string()
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("Unreadable file name"))
                })
                .collect::<Result<Vec<_>>>()?;
            let value = if paths.is_empty() {
                text_or_stdin(text)?
            } else {
                String::new()
            };
            let changes = selo.receive_transfer_changed().await?;
            let id = selo.send_once(&link, &paths, &value).await?;
            follow(changes, &id, "Guest", false).await
        }
        Command::Devices => {
            let devices = selo.list_devices().await?;
            if devices.is_empty() {
                println!("No devices yet. Run `selo pair` to add one.");
            }
            let notes = selo.device_version_notes().await.unwrap_or_default();
            for (id, name, kind, connected) in devices {
                println!(
                    "{name}  ({kind}{}){}",
                    if connected { ", connected" } else { "" },
                    notes
                        .get(&id)
                        .map(|s| format!(" · {s}"))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        Command::Pair { link: Some(link) } => {
            println!("Paired with {}", selo.pair(&link).await?);
            Ok(())
        }
        Command::Pair { link: None } => {
            let mut paired = selo.receive_paired().await?;
            let (link, width, modules) = selo.start_pairing().await?;
            print_code(width as usize, &modules);
            println!("Scan this with Selo on the other device, or open this link there:\n{link}");
            tokio::select! {
                Some(signal) = paired.next() => {
                    println!("\nPaired with {}", signal.args()?.name);
                }
                _ = tokio::signal::ctrl_c() => selo.stop_pairing().await?,
            }
            Ok(())
        }
        Command::Unpair { device } => {
            let (id, name) = pick(&selo, Some(device)).await?;
            selo.unpair(&id).await?;
            println!("Forgot {name}");
            Ok(())
        }
    }
}

async fn pick(selo: &SeloProxy<'_>, wanted: Option<String>) -> Result<(String, String)> {
    let devices = selo.list_devices().await?;
    let names = |d: &[DeviceRow]| {
        d.iter()
            .map(|d| d.1.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let matching: Vec<_> = match &wanted {
        None => devices.iter().collect(),
        Some(wanted) => {
            let wanted = wanted.to_lowercase();
            let exact: Vec<_> = devices
                .iter()
                .filter(|(id, name, ..)| name.to_lowercase() == wanted || *id == wanted)
                .collect();
            if exact.is_empty() {
                devices
                    .iter()
                    .filter(|d| d.1.to_lowercase().contains(&wanted))
                    .collect()
            } else {
                exact
            }
        }
    };
    match matching.as_slice() {
        [(id, name, ..)] => Ok((id.clone(), name.clone())),
        [] if devices.is_empty() => bail!("No devices yet. Run `selo pair` to add one."),
        [] => bail!("No device has that name. Paired: {}", names(&devices)),
        _ => bail!("Choose a device with --device: {}", names(&devices)),
    }
}

/// The devices to send to, each once.
async fn pick_many(selo: &SeloProxy<'_>, to: Targets) -> Result<Vec<(String, String)>> {
    if to.all {
        let devices = selo.list_devices().await?;
        if devices.is_empty() {
            bail!("No devices yet. Run `selo pair` to add one.");
        }
        return Ok(devices.into_iter().map(|d| (d.0, d.1)).collect());
    }
    if to.device.is_empty() {
        return Ok(vec![pick(selo, None).await?]);
    }
    let mut picked = Vec::new();
    for name in to.device {
        let device = pick(selo, Some(name)).await?;
        if !picked.contains(&device) {
            picked.push(device);
        }
    }
    Ok(picked)
}

fn ids(devices: &[(String, String)]) -> Vec<&str> {
    devices.iter().map(|(id, _)| id.as_str()).collect()
}

fn text_or_stdin(text: Option<String>) -> Result<String> {
    if let Some(text) = text {
        return Ok(text);
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    Ok(text)
}

async fn follow_all(
    mut changes: TransferChangedStream,
    transfers: Vec<String>,
    devices: Vec<(String, String)>,
) -> Result<()> {
    let names = devices.into_iter().map(|(_, name)| name);
    let mut left: HashMap<_, _> = transfers.into_iter().zip(names).collect();
    if left.len() == 1
        && let Some((transfer, name)) = left.iter().next()
    {
        return follow(changes, transfer, name, false).await;
    }
    let mut waiting = HashSet::new();
    let mut failures = Vec::new();
    while !left.is_empty() {
        let Some(signal) = changes.next().await else {
            bail!("the Selo service stopped");
        };
        let t = signal.args()?.transfer;
        let text = |key: &str| {
            t.get(key)
                .and_then(|v| <&str>::try_from(v).ok())
                .unwrap_or_default()
        };
        let id = text("id");
        let Some(name) = left.get(id) else {
            continue;
        };
        match text("phase") {
            "waiting" => {
                if waiting.insert(id.to_owned()) {
                    eprintln!("Waiting for {name}. Ctrl+C leaves it queued");
                }
                continue;
            }
            "done" => println!("Sent to {name}"),
            "failed" => failures.push(format!("Could not send to {name}: {}", text("error"))),
            "cancelled" => failures.push(format!("Cancelled for {name}")),
            _ => continue,
        }
        left.remove(id);
    }
    if !failures.is_empty() {
        bail!("{}", failures.join("\n"));
    }
    Ok(())
}

async fn follow(
    mut changes: TransferChangedStream,
    transfer: &str,
    device: &str,
    mut awaiting_offer: bool,
) -> Result<()> {
    let live = std::io::stderr().is_terminal();
    let mut waiting = false;
    let expiry = tokio::time::sleep(std::time::Duration::from_secs(600));
    tokio::pin!(expiry);
    loop {
        let signal = tokio::select! {
            next = changes.next() => match next {
                Some(signal) => signal,
                None => break,
            },
            _ = &mut expiry, if awaiting_offer => bail!("Receive code expired. Run selo receive again."),
        };
        let t = signal.args()?.transfer;
        let text = |key: &str| {
            t.get(key)
                .and_then(|v| <&str>::try_from(v).ok())
                .unwrap_or_default()
        };
        let number = |key: &str| {
            t.get(key)
                .and_then(|v| u64::try_from(v).ok())
                .unwrap_or_default()
        };
        if text("id") != transfer {
            continue;
        }
        awaiting_offer = false;
        let status = |line: String| {
            if live {
                eprint!("\r\x1b[K{line}");
                let _ = std::io::stderr().flush();
            }
        };
        match text("phase") {
            "connecting" if !waiting => status(format!("Connecting to {device}…")),
            "waiting" if !waiting => {
                waiting = true;
                if live {
                    status(format!("Waiting for {device}. Ctrl+C leaves it queued"));
                } else {
                    eprintln!("Waiting for {device} (queued)");
                }
            }
            "active" => {
                let (done, total) = (number("done"), number("total").max(1));
                status(format!("{}% of {}", done * 100 / total, size(total)));
            }
            "done" => {
                status(String::new());
                if t.get("incoming")
                    .is_some_and(|v| bool::try_from(v).unwrap_or(false))
                {
                    if text("text").is_empty() {
                        println!("Received {}", text("title"));
                    } else {
                        println!("{}", text("text"));
                    }
                } else {
                    println!("Sent to {device}");
                }
                return Ok(());
            }
            "failed" => {
                status(String::new());
                bail!("{}", text("error"));
            }
            "cancelled" => {
                status(String::new());
                bail!("Cancelled");
            }
            _ => {}
        }
    }
    bail!("the Selo service stopped")
}

fn size(bytes: u64) -> String {
    let (mut value, mut unit) = (bytes as f64, "B");
    for next in ["kB", "MB", "GB", "TB"] {
        if value < 1000.0 {
            break;
        }
        (value, unit) = (value / 1000.0, next);
    }
    if unit == "B" {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {unit}")
    }
}

/// Two modules per character, dark on light in any terminal theme.
fn print_code(width: usize, modules: &[u8]) {
    let dark = |x: isize, y: isize| {
        let w = width as isize;
        (0..w).contains(&x) && (0..w).contains(&y) && modules[(y * w + x) as usize] == 1
    };
    let end = width as isize + 2;
    for y in (-2..end).step_by(2) {
        print!("\x1b[30;107m");
        for x in -2..end {
            print!(
                "{}",
                match (dark(x, y), dark(x, y + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                }
            );
        }
        println!("\x1b[0m");
    }
}
