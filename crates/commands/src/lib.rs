use std::{
    io::{IsTerminal, Read, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, bail, ensure};

mod args;
mod client;
mod progress;

pub use args::*;
pub use client::*;
use progress::follow;

#[cfg(feature = "swift")]
uniffi::setup_scaffolding!();

#[cfg(feature = "swift")]
#[uniffi::export]
pub fn run_cli(arguments: Vec<String>, client: Box<dyn CliClient>) -> Result<String, CliError> {
    let args = match Args::try_parse_from(std::iter::once("selo".to_owned()).chain(arguments)) {
        Ok(args) => args,
        Err(e) if !e.use_stderr() => return Ok(e.to_string()),
        Err(e) => return Err(CliError::Message(e.to_string())),
    };
    run(args, client.as_ref()).map_err(|e| CliError::Message(e.to_string()))
}

impl Args {
    pub fn validate(&self) -> Result<()> {
        if self.json
            && !matches!(
                self.command,
                Command::Devices
                    | Command::Transfers
                    | Command::Cancel { .. }
                    | Command::Send { .. }
                    | Command::Text { .. }
                    | Command::SendOnce { .. }
            )
        {
            bail!("--json supports devices, transfers, cancel, send, text and send-once");
        }
        Ok(())
    }

    pub fn watches_transfers(&self) -> bool {
        matches!(
            self.command,
            Command::Send {
                background: false,
                ..
            } | Command::Text {
                background: false,
                ..
            } | Command::SendOnce {
                background: false,
                ..
            } | Command::Receive
        )
    }
}

pub fn run(args: Args, client: &dyn CliClient) -> Result<String> {
    args.validate()?;
    let json = args.json;
    match args.command {
        #[cfg(target_os = "linux")]
        Command::Daemon | Command::Service { .. } => {
            bail!("Use the Linux service manager for this command.")
        }
        Command::Devices => {
            let devices = client.devices()?;
            if json {
                return Ok(serde_json::to_string(&devices)?);
            }
            if devices.is_empty() {
                return Ok(NO_DEVICES.into());
            }
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            Ok(devices
                .iter()
                .map(|d| {
                    let battery = d.battery.as_ref().map_or(String::new(), |b| {
                        let charging = if b.charging { ", charging" } else { "" };
                        format!(", battery {}%{charging}", b.percent)
                    });
                    format!(
                        "{}  ({}{}{battery}){}",
                        d.name,
                        d.kind,
                        device_status(d, now_ms),
                        if d.version_note.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", d.version_note)
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Command::Transfers => {
            let rows = client.transfers()?;
            if json {
                return Ok(serde_json::to_string(&rows)?);
            }
            Ok(rows
                .iter()
                .map(progress::transfer_line)
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Command::Cancel { id } => {
            ensure!(
                client.transfers()?.iter().any(|t| t.id == id
                    && matches!(t.phase.as_str(), "waiting" | "connecting" | "active")),
                "No pending transfer with that ID."
            );
            client.cancel(id.clone())?;
            Ok(if json {
                serde_json::json!({"id": id}).to_string()
            } else {
                format!("Cancelled {id}")
            })
        }
        Command::Send {
            to,
            files,
            background,
        } => {
            let ids = targets(&client.devices()?, to, "file")?;
            send(client, ids, files, None, None, background, json)
        }
        Command::Text {
            to,
            text,
            background,
        } => {
            let ids = targets(&client.devices()?, to, "text")?;
            send(client, ids, vec![], text, None, background, json)
        }
        Command::SendOnce {
            link,
            files,
            text,
            background,
        } => send(client, vec![], files, text, Some(link), background, json),
        Command::Clip { device, all, text } => {
            if text.is_none() && std::io::stdin().is_terminal() {
                ensure!(
                    !all && device.is_empty(),
                    "Add the text to send, or pipe it in"
                );
                return Ok(client
                    .clipboard()?
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "No clipboard received yet".into()));
            }
            let everyone = device.is_empty();
            let ids = targets(
                &client.devices()?,
                Targets {
                    device,
                    all: everyone,
                },
                "clipboard",
            )?;
            client.push_clipboard(input(text)?, ids, everyone)?;
            Ok("Clipboard sent".into())
        }
        Command::Config {
            device,
            name,
            relay,
            clipboard,
            notifications,
            calls,
            media,
            #[cfg(target_os = "linux")]
            mute_on_call,
        } => {
            #[cfg(target_os = "linux")]
            let mute = mute_on_call.map(enabled);
            #[cfg(not(target_os = "linux"))]
            let mute = None;
            ensure!(
                device.is_none() || (name.is_none() && mute.is_none()),
                "Device name and call muting apply to this computer."
            );
            let device = match device {
                Some(label) => Some(pick(&client.devices()?, Some(&label))?.id.clone()),
                None => None,
            };
            let changes = CliChanges {
                clipboard: clipboard.map(enabled),
                notifications: notifications.map(enabled),
                calls: calls.map(enabled),
                media: media.map(enabled),
            };
            let changes = (changes != CliChanges::default()).then_some(changes);
            let relay = relay.map(|s| if s == "default" { String::new() } else { s });
            if name.is_some() || relay.is_some() || changes.is_some() || mute.is_some() {
                client.configure(device.clone(), name, relay, changes, mute)?;
            }
            let settings = client.settings(device.clone())?;
            let mut out = if device.is_some() {
                format!("Sharing with {}:", settings.name)
            } else {
                format!(
                    "Device: {}\nDownload folder: {}\nRelay: {}",
                    settings.name,
                    settings.folder,
                    if settings.relay.is_empty() {
                        "default"
                    } else {
                        &settings.relay
                    }
                )
            };
            let f = settings.features;
            out += &format!(
                "\nClipboard: {}\nNotifications: {}\nCalls: {}",
                state(f.clipboard),
                state(f.notifications),
                state(f.calls)
            );
            if let Some(media) = f.media {
                out += &format!("\nMedia: {}", state(media));
            }
            if let Some(mute) = settings.mute_on_call {
                out += &format!("\nMute on calls: {}", state(mute));
            }
            Ok(out)
        }
        Command::Notifications {
            device,
            app,
            all,
            state: change,
        } => {
            let devices = client.devices()?;
            let d = pick(&devices, device.as_deref())?;
            if let Some(change) = change {
                ensure!(
                    all || app.as_ref().is_some_and(|s| !s.trim().is_empty()),
                    "Choose --app <ID> or --all"
                );
                client.filter(d.id.clone(), app, enabled(change))?;
            }
            let result = client.apps(d.id.clone())?;
            let mut out = format!(
                "Notifications from {}\nNew apps: {}",
                d.name,
                state(result.allow_new)
            );
            for a in result.apps {
                out += &format!("\n{}  {}  {}", state(a.enabled), a.id, a.name);
            }
            Ok(out)
        }
        Command::Ring { device } => {
            let devices = client.devices()?;
            ring(client, &pick(&devices, Some(&device))?.id)
        }
        Command::Unpair { device } => {
            let devices = client.devices()?;
            let d = pick(&devices, Some(&device))?;
            client.unpair(d.id.clone())?;
            Ok(format!("Forgot {}", d.name))
        }
        Command::Leave { anyway } => {
            ensure!(!client.devices()?.is_empty(), NO_DEVICES);
            eprintln!("Telling your other devices…");
            ensure!(
                client.leave(anyway)?,
                "None of your devices could be reached. Use 'selo leave --anyway' to leave, \
                 then remove this device on one of them."
            );
            Ok("This device left your network".into())
        }
        Command::Pair { link: Some(link) } => Ok(format!("Paired with {}", client.pair(link)?)),
        Command::Pair { link: None } => {
            let link = client.start_pairing()?;
            let result = wait_for_pair(client, &link);
            client.stop_pairing()?;
            result
        }
        Command::Receive => {
            let code = client.receive()?;
            let result = show_link(
                &code.link,
                "One transfer only. Share privately. Expires in 10 minutes.",
            )
            .and_then(|()| follow(client, std::slice::from_ref(&code.id), true, false));
            client.stop_receiving(code.id)?;
            result
        }
    }
}

fn enabled(s: Switch) -> bool {
    s == Switch::On
}
fn state(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

const NO_DEVICES: &str = "No devices yet. Run 'selo pair' to add one.";

fn device_status(d: &CliDevice, now_ms: u64) -> String {
    if d.connected {
        return ", connected".into();
    }
    let Some(last) = d.last_seen_ms else {
        return String::new();
    };
    let (count, unit) = match now_ms.saturating_sub(last) / 60_000 {
        0 => return ", last seen just now".into(),
        m @ 1..60 => (m, "minute"),
        m @ 60..1440 => (m / 60, "hour"),
        m => (m / 1440, "day"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!(", last seen {count} {unit}{plural} ago")
}

fn pick<'a>(devices: &'a [CliDevice], label: Option<&str>) -> Result<&'a CliDevice> {
    ensure!(!devices.is_empty(), NO_DEVICES);
    let matches: Vec<_> = if let Some(label) = label {
        ensure!(!label.trim().is_empty(), "Choose a device with --device");
        if let Some(device) = devices.iter().find(|d| d.id == label) {
            return Ok(device);
        }
        let wanted = label.to_lowercase();
        let exact: Vec<_> = devices
            .iter()
            .filter(|d| d.name.to_lowercase() == wanted)
            .collect();
        if exact.is_empty() {
            devices
                .iter()
                .filter(|d| d.name.to_lowercase().contains(&wanted))
                .collect()
        } else {
            exact
        }
    } else {
        devices.iter().collect()
    };
    let names = || {
        devices
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match matches.as_slice() {
        [d] => Ok(d),
        [] => bail!("No device has that name. Paired: {}", names()),
        _ => bail!(
            "Choose a device with --device: {}. Use 'selo devices --json' for IDs.",
            names()
        ),
    }
}

fn targets(devices: &[CliDevice], to: Targets, capability: &str) -> Result<Vec<String>> {
    let takes = |d: &CliDevice| d.receives.iter().any(|name| name == capability);
    if to.all {
        ensure!(!devices.is_empty(), NO_DEVICES);
        let ids: Vec<_> = devices
            .iter()
            .filter(|d| takes(d))
            .map(|d| d.id.clone())
            .collect();
        ensure!(!ids.is_empty(), "No paired device accepts this right now.");
        return Ok(ids);
    }
    // Resolve names against every peer. Filtering first could redirect an
    // explicit request to a different device with a similar name.
    let select = |label: Option<&str>| -> Result<&CliDevice> {
        let d = pick(devices, label)?;
        ensure!(takes(d), "{} doesn’t accept this right now.", d.name);
        Ok(d)
    };
    if to.device.is_empty() {
        return Ok(vec![select(None)?.id.clone()]);
    }
    let mut ids = Vec::new();
    for label in to.device {
        let d = select(Some(&label))?;
        if !ids.contains(&d.id) {
            ids.push(d.id.clone())
        }
    }
    Ok(ids)
}

fn input(text: Option<String>) -> Result<String> {
    if let Some(text) = text {
        return Ok(text);
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    ensure!(!text.is_empty(), "Enter text or pipe it on standard input.");
    Ok(text)
}

fn send(
    client: &dyn CliClient,
    ids: Vec<String>,
    files: Vec<PathBuf>,
    text: Option<String>,
    link: Option<String>,
    background: bool,
    json: bool,
) -> Result<String> {
    let paths = files
        .iter()
        .map(|f| {
            let path = std::path::absolute(f)?;
            path.into_os_string()
                .into_string()
                .map_err(|_| anyhow::anyhow!("{} has an unreadable name", f.display()))
        })
        .collect::<Result<Vec<_>>>()?;
    let text = if paths.is_empty() {
        input(text)?
    } else {
        String::new()
    };
    let transfers = client.send(ids, paths, text, link)?;
    ensure!(
        !transfers.is_empty(),
        "The service returned no transfer IDs."
    );
    let out = if background {
        transfers.join("\n")
    } else {
        follow(client, &transfers, false, json)?
    };
    if json {
        let status = if background { "queued" } else { "done" };
        Ok(serde_json::json!({"ids": transfers, "status": status}).to_string())
    } else {
        Ok(out)
    }
}

fn wait_for_pair(client: &dyn CliClient, link: &str) -> Result<String> {
    show_link(
        link,
        "Scan this with Selo on the other device, or open this link there:",
    )?;
    loop {
        match client.next_event(None)? {
            CliEvent::Paired(name) => return Ok(format!("Paired with {name}")),
            CliEvent::Interrupted => return Ok(String::new()),
            _ => {}
        }
    }
}

/// Follows the ringing until it stops, here or on the device.
fn ring(client: &dyn CliClient, id: &str) -> Result<String> {
    client.ring(id.into(), true)?;
    let mut hint = ". Ctrl+C stops it";
    let mut shown = String::new();
    let mut stopping = false;
    loop {
        let devices = client.devices()?;
        let status = devices.into_iter().find(|d| d.id == id);
        let Some(status) = status.and_then(|d| d.ring) else {
            bail!("The Selo service restarted. The device may still ring.");
        };
        if status.failed && (stopping || !status.on) {
            bail!(status.note);
        }
        if !status.on {
            return Ok(status.note);
        }
        if status.note != shown {
            eprintln!("{}{hint}", status.note);
            hint = "";
            shown = status.note;
        }
        if let CliEvent::Interrupted = client.next_event(None)? {
            ensure!(!stopping, "Stopped waiting. The device may still ring.");
            client.ring(id.into(), false)?;
            stopping = true;
        }
    }
}

fn show_link(link: &str, hint: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    if out.is_terminal() {
        let code = qrcode::QrCode::with_error_correction_level(link, qrcode::EcLevel::L)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        for line in code
            .render::<qrcode::render::unicode::Dense1x2>()
            .build()
            .lines()
        {
            writeln!(out, "\x1b[30;107m{line}\x1b[0m")?;
        }
    }
    writeln!(out, "{hint}\n{link}")?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str) -> CliDevice {
        CliDevice {
            id: id.into(),
            name: name.into(),
            kind: "phone".into(),
            connected: false,
            version_note: String::new(),
            last_seen_ms: None,
            receives: vec!["file".into(), "text".into()],
            battery: None,
            ring: None,
        }
    }

    #[test]
    fn last_seen_is_relative_only_for_known_offline_devices() {
        let mut phone = device("1", "Phone");
        assert_eq!(device_status(&phone, 0), "");
        assert!(
            serde_json::to_value(&phone)
                .unwrap()
                .get("lastSeenMs")
                .is_none()
        );
        phone.last_seen_ms = Some(1000);
        assert_eq!(serde_json::to_value(&phone).unwrap()["lastSeenMs"], 1000);
        assert_eq!(device_status(&phone, 999), ", last seen just now");
        assert_eq!(device_status(&phone, 61_000), ", last seen 1 minute ago");
        assert_eq!(device_status(&phone, 7_201_000), ", last seen 2 hours ago");
        assert_eq!(device_status(&phone, 86_401_000), ", last seen 1 day ago");
        phone.connected = true;
        assert_eq!(device_status(&phone, 61_000), ", connected");
    }

    #[test]
    fn choose_exact_name_before_substrings_and_deduplicate() {
        let devices = [device("1", "Phone"), device("2", "Old phone")];
        let selected = targets(
            &devices,
            Targets {
                device: vec!["phONE".into(), "1".into(), "old".into()],
                all: false,
            },
            "text",
        )
        .unwrap();
        assert_eq!(selected, ["1", "2"]);
    }

    #[test]
    fn all_only_sends_to_devices_accepting_the_requested_content() {
        let mut reader = device("1", "Reader");
        reader.receives = vec!["org.example.progress".into()];
        let mut notes = device("2", "Notes");
        notes.receives = vec!["text".into(), "clipboard".into()];
        let devices = [reader, notes, device("3", "Laptop")];
        let all = || Targets {
            device: vec![],
            all: true,
        };
        assert_eq!(targets(&devices, all(), "file").unwrap(), ["3"]);
        assert_eq!(targets(&devices, all(), "text").unwrap(), ["2", "3"]);
        assert_eq!(targets(&devices, all(), "clipboard").unwrap(), ["2"]);
        assert!(targets(&devices[..1], all(), "text").is_err());
    }

    #[test]
    fn an_explicit_target_is_never_skipped_or_substituted() {
        let mut reader = device("1", "Reader");
        reader.receives.clear();
        let devices = [reader, device("2", "Reader Pro")];
        let to = Targets {
            device: vec!["2".into(), "Reader".into()],
            all: false,
        };
        let error = targets(&devices, to, "file").unwrap_err();
        assert!(error.to_string().contains("Reader doesn’t accept"));
    }

    #[test]
    fn ambiguous_or_empty_names_do_not_send() {
        let devices = [device("1", "Phone"), device("2", "Phone")];
        for name in [None, Some("phone"), Some("ph"), Some(""), Some("Unknown")] {
            assert!(pick(&devices, name).is_err());
        }
        assert_eq!(pick(&devices, Some("2")).unwrap().id, "2");
        assert!(
            targets(
                &[],
                Targets {
                    device: vec![],
                    all: true,
                },
                "file",
            )
            .is_err()
        );
    }

    #[test]
    fn json_and_event_subscription_follow_the_command() {
        for verb in ["send", "text", "send-once"] {
            let value = Args::try_parse_from(["selo", verb, "value", "--json"]).unwrap();
            assert!(value.validate().is_ok() && value.watches_transfers());
            let background =
                Args::try_parse_from(["selo", verb, "value", "--background", "--json"]).unwrap();
            assert!(background.validate().is_ok() && !background.watches_transfers());
        }
        assert!(
            Args::try_parse_from(["selo", "pair", "--json"])
                .unwrap()
                .validate()
                .is_err()
        );
        assert!(Args::try_parse_from(["selo", "text", "--all", "-d", "Phone", "Message"]).is_err());
    }
}
