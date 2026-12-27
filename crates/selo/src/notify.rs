//! Desktop notifications for things that happened without the user watching.

use std::{collections::HashMap, path::PathBuf, process::Stdio, sync::Arc};

use anyhow::Result;
use futures_util::StreamExt;
use selo_engine::{
    CallAlert, CallEvent, CallPhase, Direction, EndpointId, Engine, NotificationEvent, Phase,
    Transfer,
};
use tokio::sync::Mutex;
use zbus::{Connection, Variant, object_server::InterfaceRef, proxy};

use crate::{
    audio::CallMuter,
    bus::{Service, title},
};

#[proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Variant<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;

    fn close_notification(&self, id: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
}

#[proxy(
    interface = "org.freedesktop.FileManager1",
    default_service = "org.freedesktop.FileManager1",
    default_path = "/org/freedesktop/FileManager1"
)]
trait FileManager {
    fn show_items(&self, uris: &[String], startup_id: &str) -> zbus::Result<()>;
}

/// `NotificationClosed` reason: the user dismissed it.
const DISMISSED: u32 = 2;

/// A notification or call on another device, and its id there.
type RemoteId = (EndpointId, String);

enum Subject {
    Files(Vec<PathBuf>),
    Text(String),
}

pub struct Notifier {
    proxy: NotificationsProxy<'static>,
    files: FileManagerProxy<'static>,
    service: InterfaceRef<Service>,
    engine: Engine,
    muter: Arc<CallMuter>,
    open: Mutex<HashMap<u32, Subject>>,
    /// Shown while a transfer waits, and replaced once it is through.
    waiting: Mutex<HashMap<String, u32>>,
    /// Notifications of other devices that are on screen here.
    mirrored: Mutex<HashMap<RemoteId, (u32, String)>>,
    calls: Mutex<HashMap<RemoteId, u32>>,
}

impl Notifier {
    pub async fn new(
        bus: &Connection,
        service: InterfaceRef<Service>,
        engine: Engine,
        muter: Arc<CallMuter>,
    ) -> Result<Self> {
        Ok(Self {
            proxy: NotificationsProxy::new(bus).await?,
            files: FileManagerProxy::new(bus).await?,
            service,
            engine,
            muter,
            open: Default::default(),
            waiting: Default::default(),
            mirrored: Default::default(),
            calls: Default::default(),
        })
    }

    async fn show(
        &self,
        replaces: u32,
        summary: &str,
        body: &str,
        actions: &[&str],
    ) -> Option<u32> {
        self.show_with(replaces, summary, body, actions, HashMap::new())
            .await
    }

    async fn show_with(
        &self,
        replaces: u32,
        summary: &str,
        body: &str,
        actions: &[&str],
        mut hints: HashMap<&str, Variant<'_>>,
    ) -> Option<u32> {
        hints.insert("desktop-entry", crate::bus::NAME.into());
        let icon = crate::bus::NAME;
        match self
            .proxy
            .notify(
                "Selo",
                replaces,
                icon,
                summary,
                &escape(body),
                actions,
                hints,
                -1,
            )
            .await
        {
            Ok(id) => Some(id),
            Err(e) => {
                tracing::warn!("desktop notification failed: {e}");
                None
            }
        }
    }

    pub async fn transfer(&self, t: &Transfer) {
        let peer = &t.peer_name;
        let replaces = match t.phase {
            Phase::Connecting | Phase::Active => return,
            _ => self.waiting.lock().await.remove(&t.id).unwrap_or(0),
        };
        match (t.direction, t.phase) {
            (Direction::Receive, Phase::Done) => {
                let (summary, body, actions, subject) = match &t.text {
                    Some(text) if is_link(text) => (
                        format!("From {peer}"),
                        text.clone(),
                        vec!["default", "Open", "copy", "Copy"],
                        Subject::Text(text.trim().into()),
                    ),
                    Some(text) => (
                        format!("From {peer}"),
                        text.chars().take(300).collect(),
                        vec!["copy", "Copy"],
                        Subject::Text(text.clone()),
                    ),
                    None => {
                        let folder = t
                            .saved
                            .first()
                            .and_then(|p| p.parent())
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                            .or_else(|| {
                                self.engine
                                    .download_dir()
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                            })
                            .unwrap_or_else(|| "Downloads".into());
                        (
                            format!("Received from {peer}"),
                            format!("{}\nSaved to {folder}", title(t)),
                            vec!["default", "Open", "show", "Show in Files"],
                            Subject::Files(t.saved.clone()),
                        )
                    }
                };
                if let Some(id) = self.show(replaces, &summary, &body, &actions).await {
                    self.open.lock().await.insert(id, subject);
                }
            }
            (Direction::Send, Phase::Waiting) => {
                let summary = format!("Waiting for {peer}");
                let body = format!("{} will be sent once it can be reached", title(t));
                if let Some(id) = self.show(replaces, &summary, &body, &[]).await {
                    self.waiting.lock().await.insert(t.id.clone(), id);
                }
            }
            (Direction::Send, Phase::Done) => {
                let hints = HashMap::from([("transient", true.into())]);
                self.show_with(replaces, &format!("Sent to {peer}"), &title(t), &[], hints)
                    .await;
            }
            (_, Phase::Failed) => {
                let verb = if t.direction == Direction::Send {
                    "send to"
                } else {
                    "receive from"
                };
                let body = t.error.clone().unwrap_or_default();
                self.show(replaces, &format!("Could not {verb} {peer}"), &body, &[])
                    .await;
            }
            _ => {}
        }
    }

    pub async fn relay_warning(&self, message: &str) {
        self.show(0, "Selo connection", message, &[]).await;
    }

    pub async fn desktop_setup(&self, notice: &str) -> bool {
        self.show(0, "Selo desktop integration", notice, &[])
            .await
            .is_some()
    }

    pub async fn paired(&self, name: &str) {
        self.show(
            0,
            "Device paired",
            &format!("{name} can now send files to this computer"),
            &[],
        )
        .await;
    }

    pub async fn remote_notification(&self, event: &NotificationEvent) {
        let n = &event.notification;
        let (summary, body) = remote_text(&n.app, &n.title, &n.text, &event.peer_name);
        let key = (event.peer, n.id.clone());
        // Held while showing, so that closing it at once is not missed.
        let mut mirrored = self.mirrored.lock().await;
        let replaces = mirrored.get(&key).map_or(0, |(id, _)| *id);
        let hints = HashMap::from([("category", "im.received".into())]);
        let actions = ["dismiss", "Dismiss", "mute-app", "Mute app here"];
        if let Some(id) = self
            .show_with(replaces, summary, &body, &actions, hints)
            .await
        {
            mirrored.insert(key, (id, n.app_id.clone()));
        }
    }

    /// The notification is gone on the device it came from.
    pub async fn dismiss_remote(&self, peer: EndpointId, id: &str) {
        let shown = self.mirrored.lock().await.remove(&(peer, id.to_owned()));
        self.close(shown.map(|(id, _)| id)).await;
    }

    pub async fn call_alert(&self, event: &CallEvent) {
        self.muter
            .on_call(event.peer, event.call.id.clone(), event.call.phase)
            .await;
        let key = (event.peer, event.call.id.clone());
        let mut calls = self.calls.lock().await;
        match event.call.phase {
            CallPhase::Ringing => {
                let replaces = calls.get(&key).copied().unwrap_or(0);
                let hints = HashMap::from([
                    ("category", "call.incoming".into()),
                    // Critical: stays on screen for as long as it rings.
                    ("urgency", 2u8.into()),
                ]);
                let body = call_text(&event.call, &event.peer_name);
                if let Some(id) = self
                    .show_with(replaces, "Incoming call", &body, &[], hints)
                    .await
                {
                    calls.insert(key, id);
                }
            }
            CallPhase::Talking | CallPhase::Ended => self.close(calls.remove(&key)).await,
        }
    }

    async fn close(&self, id: Option<u32>) {
        if let Some(id) = id
            && let Err(e) = self.proxy.close_notification(id).await
        {
            tracing::debug!("notification not closed: {e}");
        }
    }

    pub async fn run(&self) -> Result<()> {
        let mut invoked = self.proxy.receive_action_invoked().await?;
        let mut closed = self.proxy.receive_notification_closed().await?;
        loop {
            tokio::select! {
                Some(signal) = invoked.next() => {
                    let args = signal.args()?;
                    self.clicked(args.id, &args.action).await;
                }
                Some(signal) = closed.next() => {
                    // The shell may report the click after the closing.
                    let args = signal.args()?;
                    let (id, reason) = (args.id, args.reason);
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    if let Some(Some(signal)) = futures_util::FutureExt::now_or_never(invoked.next()) {
                        let args = signal.args()?;
                        self.clicked(args.id, &args.action).await;
                    }
                    self.open.lock().await.remove(&id);
                    self.calls.lock().await.retain(|_, shown| *shown != id);
                    let remote = self.take_mirrored(id).await;
                    if reason == DISMISSED && let Some(((peer, id), _)) = remote {
                        self.engine.dismiss_notification(peer, id);
                    }
                }
                else => return Ok(()),
            }
        }
    }

    async fn clicked(&self, id: u32, action: &str) {
        if let Some(subject) = self.open.lock().await.remove(&id) {
            self.act(subject, action).await;
        } else if matches!(action, "dismiss" | "mute-app")
            && let Some(((peer, key), app)) = self.take_mirrored(id).await
        {
            if action == "dismiss" {
                self.engine.dismiss_notification(peer, key);
            } else {
                if let Err(e) = self.engine.set_notification_app(peer, Some(&app), false) {
                    tracing::warn!("could not mute app: {e}");
                }
                self.close(Some(id)).await;
            }
        }
    }

    async fn take_mirrored(&self, id: u32) -> Option<(RemoteId, String)> {
        let mut mirrored = self.mirrored.lock().await;
        let key = mirrored
            .iter()
            .find(|(_, (shown, _))| *shown == id)?
            .0
            .clone();
        let (_, app) = mirrored.remove(&key)?;
        Some((key, app))
    }

    async fn act(&self, subject: Subject, action: &str) {
        match (subject, action) {
            (Subject::Text(text), "copy") => {
                let _ = Service::copy_requested(self.service.signal_emitter(), &text).await;
            }
            (Subject::Text(link), _) => open(&link),
            (Subject::Files(paths), "show") => {
                let uris: Vec<_> = paths.iter().map(|p| to_uri(p)).collect();
                if self.files.show_items(&uris, "").await.is_err()
                    && let Some(folder) = paths.first().and_then(|p| p.parent())
                {
                    open(&folder.to_string_lossy());
                }
            }
            (Subject::Files(paths), _) => match paths.as_slice() {
                [one] => open(&one.to_string_lossy()),
                [first, ..] => open(&first.parent().unwrap_or(first).to_string_lossy()),
                [] => {}
            },
        }
    }
}

/// Summary and body for a notification of another device.
fn remote_text<'a>(app: &'a str, title: &'a str, text: &str, peer: &str) -> (&'a str, String) {
    let summary = [title, app]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("Notification");
    let mut body = if app.is_empty() || app == summary {
        peer.to_owned()
    } else {
        format!("{app} · {peer}")
    };
    if !text.is_empty() {
        body = format!("{body}\n{text}");
    }
    (summary, body)
}

fn call_text(call: &CallAlert, peer: &str) -> String {
    let caller = if call.caller.is_empty() {
        "Unknown caller"
    } else {
        &call.caller
    };
    match call.app.as_str() {
        "" | "Phone" => format!("{caller} on {peer}"),
        app => format!("{caller} ({app}) on {peer}"),
    }
}

fn open(target: &str) {
    let child = std::process::Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
}

fn is_link(text: &str) -> bool {
    let text = text.trim();
    (text.starts_with("https://") || text.starts_with("http://"))
        && !text.contains(char::is_whitespace)
}

/// Notification bodies are markup.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn to_uri(path: &std::path::Path) -> String {
    let mut uri = String::from("file://");
    for &b in std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()) {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_remote_notifications() {
        let text = |app, title, text| remote_text(app, title, text, "Pixel");
        assert_eq!(
            text("Chat", "Dana", "Hi"),
            ("Dana", "Chat · Pixel\nHi".into())
        );
        assert_eq!(text("Chat", "", "Hi"), ("Chat", "Pixel\nHi".into()));
        assert_eq!(text("Chat", "Chat", ""), ("Chat", "Pixel".into()));
        assert_eq!(text("", "", ""), ("Notification", "Pixel".into()));
    }

    #[test]
    fn describes_calls() {
        let text = |caller: &str, app: &str| {
            let call = CallAlert {
                id: "1".into(),
                caller: caller.into(),
                app: app.into(),
                phase: CallPhase::Ringing,
                timestamp_ms: 0,
            };
            call_text(&call, "Pixel")
        };
        assert_eq!(text("Dana", "Phone"), "Dana on Pixel");
        assert_eq!(text("Dana", "Signal"), "Dana (Signal) on Pixel");
        assert_eq!(text("", ""), "Unknown caller on Pixel");
    }
}
