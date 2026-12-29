//! Desktop notifications for things that happened without the user watching.

use crate::i18n::{message, tr};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use futures_util::{FutureExt, StreamExt};
use selo_engine::{
    CallAlert, CallEvent, CallPhase, Direction, EndpointId, Engine, NotificationAction,
    NotificationButton, NotificationEvent, Phase, RingStatus, Transfer, content,
};
use tokio::sync::Mutex;
use zbus::{
    Connection, OwnedVariant, Variant,
    fdo::{self, DBusProxy},
    interface,
    object_server::InterfaceRef,
    proxy,
};

use crate::{
    audio::CallMuter,
    bus::{Service, title},
    system,
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";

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

    fn get_capabilities(&self) -> zbus::Result<Vec<String>>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;

    /// A text typed into the notification. Only with the `inline-reply` capability.
    #[zbus(signal)]
    fn notification_replied(&self, id: u32, text: String) -> zbus::Result<()>;

    /// Comes before a click, and lets the window that it opens come to the front.
    #[zbus(signal)]
    fn activation_token(&self, id: u32, token: String) -> zbus::Result<()>;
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

/// The action that turns into a text field where the server can do that.
const INLINE_REPLY: &str = "inline-reply";

/// More would not fit next to our own.
const MAX_REMOTE_BUTTONS: usize = 3;

/// How long a reply may take before the user hears that it is on its way.
const QUICK: Duration = Duration::from_secs(2);

/// A press of a button on a notification of another device.
#[derive(Clone)]
struct Press {
    peer: EndpointId,
    peer_name: String,
    /// Of the notification and of the button.
    title: String,
    button: String,
    action: NotificationAction,
    /// What says that it failed, until the next try is over.
    shown: Option<u32>,
}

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
    mirrored: Mutex<HashMap<RemoteId, (u32, NotificationEvent)>>,
    /// What the last few reply windows were opened for.
    answering: Mutex<VecDeque<(u32, NotificationEvent)>>,
    /// Presses that did not work out and can be tried again.
    failed: Mutex<HashMap<u32, Press>>,
    calls: Mutex<HashMap<RemoteId, u32>>,
    /// Devices that were asked to ring.
    rings: Mutex<HashMap<EndpointId, (u32, RingStatus)>>,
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
            answering: Default::default(),
            failed: Default::default(),
            calls: Default::default(),
            rings: Default::default(),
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
        // The notification stays, to open it again or copy it.
        if let Some(link) = t.link() {
            self.open_link(link, None);
        }
        let peer = &t.peer_name;
        let replaces = match t.phase {
            Phase::Connecting | Phase::Active => return,
            _ => self.waiting.lock().await.remove(&t.id).unwrap_or(0),
        };
        match (t.direction, t.phase) {
            (Direction::Receive, Phase::Done) => {
                let (summary, body, actions, subject) = match &t.text {
                    Some(text) if is_link(text) => (
                        message("From {0}", peer),
                        text.clone(),
                        vec!["default", tr("Open"), "copy", tr("Copy")],
                        Subject::Text(text.trim().into()),
                    ),
                    Some(text) => (
                        message("From {0}", peer),
                        text.chars().take(300).collect(),
                        vec!["copy", tr("Copy")],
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
                            .unwrap_or_else(|| tr("Downloads").into());
                        (
                            message("Received from {0}", peer),
                            format!("{}\n{}", title(t), message("Saved to {0}", &folder)),
                            vec!["default", tr("Open"), "show", tr("Show in Files")],
                            Subject::Files(t.saved.clone()),
                        )
                    }
                };
                if let Some(id) = self.show(replaces, &summary, &body, &actions).await {
                    self.open.lock().await.insert(id, subject);
                }
            }
            (Direction::Send, Phase::Waiting) => {
                let summary = message("Waiting for {0}", peer);
                let body = message("{0} will be sent when it is back", &title(t));
                if let Some(id) = self.show(replaces, &summary, &body, &[]).await {
                    self.waiting.lock().await.insert(t.id.clone(), id);
                }
            }
            (Direction::Send, Phase::Done) => {
                let hints = HashMap::from([("transient", true.into())]);
                self.show_with(
                    replaces,
                    &message("Sent to {0}", peer),
                    &title(t),
                    &[],
                    hints,
                )
                .await;
            }
            (_, Phase::Failed) => {
                let summary = if t.direction == Direction::Send {
                    message("Could not send to {0}", peer)
                } else {
                    message("Could not receive from {0}", peer)
                };
                let body = t.error.clone().unwrap_or_default();
                self.show(replaces, &summary, &body, &[]).await;
            }
            _ => {}
        }
    }

    pub async fn relay_warning(&self, message: &str) {
        self.show(0, tr("Selo connection"), message, &[]).await;
    }

    pub async fn desktop_setup(&self, notice: &str) -> bool {
        self.show(0, tr("Selo desktop integration"), notice, &[])
            .await
            .is_some()
    }

    pub async fn paired(&self, name: &str) {
        self.show(
            0,
            tr("Device paired"),
            &message("Paired with {0}", name),
            &[],
        )
        .await;
    }

    pub async fn remote_notification(&self, event: &NotificationEvent) {
        let n = &event.notification;
        let (summary, body) = remote_text(&n.app, &n.title, &n.text, &event.peer_name);
        let key = (event.peer, n.id.clone());
        let (buttons, inline) = self.remote_buttons(&n.buttons).await;
        let mut hints = HashMap::from([("category", "im.received".into())]);
        if let Some(label) = &inline {
            hints.insert("x-kde-reply-submit-button-text", tr("Send").into());
            hints.insert("x-kde-reply-placeholder-text", label.as_str().into());
        }
        // Held while showing, so that closing it at once is not missed.
        let mut mirrored = self.mirrored.lock().await;
        let replaces = mirrored.get(&key).map_or(0, |(id, _)| *id);
        let actions = arrange(&buttons);
        if let Some(id) = self
            .show_with(replaces, summary, &body, &actions, hints)
            .await
        {
            mirrored.insert(key, (id, event.clone()));
        }
    }

    /// The buttons of another device that work here, as actions and their
    /// labels. The second is set if one of them is a text field.
    async fn remote_buttons(
        &self,
        offered: &[NotificationButton],
    ) -> (Vec<(String, String)>, Option<String>) {
        let mut buttons = Vec::new();
        let mut inline = None;
        for button in offered {
            let mut action = format!("remote:{}", button.id);
            if button.reply {
                let can = self.proxy.get_capabilities().await.unwrap_or_default();
                if can.iter().any(|c| c == INLINE_REPLY) {
                    action = INLINE_REPLY.into();
                    inline = Some(button.title.clone());
                } else if !can.iter().any(|c| c == "actions") || !has_reply_window() {
                    continue;
                }
            }
            buttons.push((action, button.title.clone()));
        }
        buttons.truncate(MAX_REMOTE_BUTTONS);
        (buttons, inline)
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
                    .show_with(replaces, tr("Incoming call"), &body, &[], hints)
                    .await
                {
                    calls.insert(key, id);
                }
            }
            CallPhase::Talking | CallPhase::Ended => self.close(calls.remove(&key)).await,
        }
    }

    /// Tells how it goes with devices that were asked to ring, as whoever
    /// asked is listening for them rather than watching a window.
    pub async fn rings(&self) {
        let peers = self.engine.peers();
        let mut rings = self.rings.lock().await;
        let gone: Vec<_> = rings
            .keys()
            .copied()
            .filter(|id| !peers.iter().any(|p| p.id == *id))
            .collect();
        for peer in gone {
            if let Some((id, _)) = rings.remove(&peer) {
                self.close(Some(id)).await;
            }
        }
        for peer in peers {
            let Some(mut status) = peer.ring else {
                rings.remove(&peer.id);
                continue;
            };
            // Keep the note, but remove Stop if the device withdrew the command.
            status.on &= peer.receives.contains(content::RING);
            let replaces = match rings.get(&peer.id) {
                Some((_, shown)) if *shown == status => continue,
                shown => shown.map_or(0, |(id, _)| *id),
            };
            let (actions, urgency): (&[&str], u8) = if status.on {
                // Critical: stays on screen for as long as it rings.
                (&["stop-ring", tr("Stop")], 2)
            } else {
                (&[], 1)
            };
            let hints = HashMap::from([("urgency", urgency.into())]);
            if let Some(id) = self
                .show_with(replaces, &peer.name, &status.note, actions, hints)
                .await
            {
                rings.insert(peer.id, (id, status));
            }
        }
    }

    async fn close(&self, id: Option<u32>) {
        if let Some(id) = id
            && let Err(e) = self.proxy.close_notification(id).await
        {
            tracing::debug!("notification not closed: {e}");
        }
    }

    pub async fn run(self: &Arc<Self>) -> Result<()> {
        let mut invoked = self.proxy.receive_action_invoked().await?;
        let mut replied = self.proxy.receive_notification_replied().await?;
        let mut tokens = self.proxy.receive_activation_token().await?;
        let mut closed = self.proxy.receive_notification_closed().await?;
        loop {
            tokio::select! {
                Some(signal) = invoked.next() => {
                    let args = signal.args()?;
                    let mut token = None;
                    while let Some(Some(signal)) = tokens.next().now_or_never() {
                        let issued = signal.args()?;
                        if issued.id == args.id {
                            token = Some(issued.token.clone());
                        }
                    }
                    self.clicked(args.id, &args.action, token).await;
                }
                Some(signal) = replied.next() => {
                    let args = signal.args()?;
                    self.replied(args.id, &args.text).await;
                }
                Some(signal) = closed.next() => {
                    // The shell may report the click after the closing.
                    let args = signal.args()?;
                    let (id, reason) = (args.id, args.reason);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    if let Some(Some(signal)) = invoked.next().now_or_never() {
                        let args = signal.args()?;
                        self.clicked(args.id, &args.action, None).await;
                    }
                    if let Some(Some(signal)) = replied.next().now_or_never() {
                        let args = signal.args()?;
                        self.replied(args.id, &args.text).await;
                    }
                    self.open.lock().await.remove(&id);
                    self.failed.lock().await.remove(&id);
                    self.calls.lock().await.retain(|_, shown| *shown != id);
                    self.rings.lock().await.retain(|_, (shown, _)| *shown != id);
                    let remote = self.take_mirrored(id).await;
                    if reason == DISMISSED && let Some(((peer, id), _)) = remote {
                        self.engine.dismiss_notification(peer, id);
                    }
                }
                else => return Ok(()),
            }
        }
    }

    async fn clicked(self: &Arc<Self>, id: u32, action: &str, token: Option<String>) {
        if let Some(subject) = self.open.lock().await.remove(&id) {
            self.act(subject, action).await;
        } else if let Some(press) = self.failed.lock().await.remove(&id) {
            match (action, &press.action.text) {
                ("default" | "retry", _) => self.press(press),
                ("copy", Some(text)) => {
                    let _ = Service::copy_requested(self.service.signal_emitter(), text).await;
                    self.close(Some(id)).await;
                }
                _ => {}
            }
        } else if action == "stop-ring" {
            let rings = self.rings.lock().await;
            let peer = rings.iter().find(|(_, (shown, _))| *shown == id);
            if let Some((peer, _)) = peer
                && let Err(e) = self.engine.ring(*peer, false)
            {
                tracing::warn!("could not stop the ringing: {e}");
            }
        } else if matches!(action, "dismiss" | "mute-app")
            && let Some(((peer, key), event)) = self.take_mirrored(id).await
        {
            if action == "dismiss" {
                self.engine.dismiss_notification(peer, key);
            } else {
                let app = &event.notification.app_id;
                if let Err(e) = self.engine.set_notification_app(peer, Some(app), false) {
                    tracing::warn!("could not mute app: {e}");
                }
                self.close(Some(id)).await;
            }
        } else if let Some(button) = action.strip_prefix("remote:")
            && let Some((_, event)) = self.take_mirrored(id).await
            && let Some(button) = event.notification.buttons.iter().find(|b| b.id == button)
        {
            if button.reply {
                let mut answering = self.answering.lock().await;
                answering.retain(|(other, _)| *other != id);
                answering.push_back((id, event));
                if answering.len() > 10 {
                    answering.pop_front();
                }
                self.open_link(format!("selo://reply/{id}"), token);
            } else {
                self.press(press(&event, button, None));
            }
        }
    }

    async fn replied(self: &Arc<Self>, id: u32, text: &str) {
        if let Some((_, event)) = self.take_mirrored(id).await {
            self.reply(&event, text);
        }
    }

    fn reply(self: &Arc<Self>, event: &NotificationEvent, text: &str) {
        let button = event.notification.buttons.iter().find(|b| b.reply);
        if let Some(button) = button
            && !text.trim().is_empty()
        {
            self.press(press(event, button, Some(text.into())));
        }
    }

    /// Has the device that a notification came from press its button, and
    /// says how that went. It can take a minute if it has to be woken.
    fn press(self: &Arc<Self>, mut press: Press) {
        let this = self.clone();
        tokio::spawn(async move {
            let text = press.action.text.as_deref();
            let act = this
                .engine
                .act_on_notification(press.peer, press.action.clone());
            tokio::pin!(act);
            let mut shown = press.shown;
            let result = tokio::select! {
                result = &mut act => result,
                () = tokio::time::sleep(QUICK) => {
                    let summary = message("Waiting for {0}", &press.peer_name);
                    this.close(shown).await;
                    shown = this.show(0, &summary, text.unwrap_or(&press.button), &[]).await;
                    act.await
                }
            };
            // Not replaced: Plasma ignores that for one that has timed out.
            this.close(shown).await;
            match (result, text) {
                (Ok(()), None) => {}
                (Ok(()), Some(text)) => {
                    let summary = message("Reply to {0} sent", &press.title);
                    let hints = HashMap::from([("transient", true.into())]);
                    this.show_with(0, &summary, text, &[], hints).await;
                }
                (Err(e), text) => {
                    let summary = match text {
                        Some(_) => message("Reply to {0}", &press.title),
                        None => format!("{}: {}", press.title, press.button),
                    };
                    let body = [Some(e.to_string().as_str()), text]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join("\n");
                    // A click on the text itself is the default action.
                    let mut actions = vec!["default", tr("Try again"), "retry", tr("Try again")];
                    if text.is_some() {
                        actions.extend(["copy", tr("Copy")]);
                    }
                    // Critical stays on screen, and resident is not cleared
                    // with the others: the text is only kept here.
                    let hints = HashMap::from([("urgency", 2u8.into()), ("resident", true.into())]);
                    let mut failed = this.failed.lock().await;
                    if let Some(id) = this.show_with(0, &summary, &body, &actions, hints).await {
                        press.shown = Some(id);
                        failed.insert(id, press);
                    }
                }
            }
        });
    }

    async fn take_mirrored(&self, id: u32) -> Option<(RemoteId, NotificationEvent)> {
        let mut mirrored = self.mirrored.lock().await;
        let key = mirrored
            .iter()
            .find(|(_, (shown, _))| *shown == id)?
            .0
            .clone();
        let (_, event) = mirrored.remove(&key)?;
        Some((key, event))
    }

    /// This service can start before the desktop and not know its display. The
    /// portal runs inside the session. Without either, as on a server,
    /// xdg-open could start a text browser that nobody sees.
    fn open_link(&self, link: String, token: Option<String>) {
        let bus = self.proxy.inner().connection().clone();
        tokio::spawn(async move {
            if portal_ready(&bus).await {
                let mut options = HashMap::<&str, Variant<'_>>::new();
                if let Some(token) = &token {
                    options.insert("activation_token", token.as_str().into());
                }
                let asked = bus
                    .call_method(
                        Some(PORTAL),
                        "/org/freedesktop/portal/desktop",
                        Some("org.freedesktop.portal.OpenURI"),
                        "OpenURI",
                        &("", &link, options),
                    )
                    .await;
                match asked {
                    Ok(_) => return,
                    Err(e) => tracing::debug!("the portal did not open a link: {e}"),
                }
            }
            let has_display = ["WAYLAND_DISPLAY", "DISPLAY"]
                .iter()
                .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()));
            if has_display {
                open(&link);
            } else {
                tracing::info!("link not opened, no desktop");
            }
        });
    }

    async fn act(&self, subject: Subject, action: &str) {
        match (subject, action) {
            (Subject::Text(text), "copy") => {
                let _ = Service::copy_requested(self.service.signal_emitter(), &text).await;
            }
            (Subject::Text(link), _) => self.open_link(link, None),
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

/// For the reply window. How a reply went is shown as a notification.
pub struct Replies(pub Arc<Notifier>);

#[interface(name = "io.github.fariszr.Selo.Replies1")]
impl Replies {
    /// What the notification says that the window was opened for.
    async fn get_message(&self, id: u32) -> fdo::Result<(String, String)> {
        let event = self.find(id).await?;
        let n = &event.notification;
        let (summary, body) = remote_text(&n.app, &n.title, &n.text, &event.peer_name);
        Ok((summary.into(), body))
    }

    async fn send(&self, id: u32, text: &str) -> fdo::Result<()> {
        let event = self.find(id).await?;
        self.0.reply(&event, text);
        let mut answering = self.0.answering.lock().await;
        answering.retain(|(other, _)| *other != id);
        Ok(())
    }
}

impl Replies {
    async fn find(&self, id: u32) -> fdo::Result<NotificationEvent> {
        let answering = self.0.answering.lock().await;
        let event = answering.iter().find(|(other, _)| *other == id);
        let gone = || fdo::Error::Failed(tr("This notification is no longer available.").into());
        event.map(|(_, event)| event.clone()).ok_or_else(gone)
    }
}

/// Whether this computer has the window for servers without a text field. An
/// older app would take the link to it for a pairing code.
fn has_reply_window() -> bool {
    const FLATPAK: &str = "flatpak/app/io.github.fariszr.Selo/current/active/files/share";
    let home = system::xdg_data_home();
    [
        home.join(FLATPAK),
        PathBuf::from("/var/lib").join(FLATPAK),
        home,
        "/usr/local/share".into(),
        "/usr/share".into(),
    ]
    .iter()
    .any(|dir| dir.join("selo-app/reply.js").is_file())
}

fn press(event: &NotificationEvent, button: &NotificationButton, text: Option<String>) -> Press {
    let n = &event.notification;
    Press {
        peer: event.peer,
        peer_name: event.peer_name.clone(),
        title: remote_text(&n.app, &n.title, "", "").0.into(),
        button: button.title.clone(),
        action: NotificationAction::new(n, button, text),
        shown: None,
    }
}

/// Puts the buttons of the other device next to ours.
fn arrange(remote: &[(String, String)]) -> Vec<&str> {
    let mut actions = vec!["dismiss", tr("Dismiss"), "mute-app", tr("Mute app here")];
    if !remote.is_empty() {
        // GNOME only shows three. Its own close button also dismisses.
        actions.rotate_left(2);
        let remote: Vec<_> = remote
            .iter()
            .flat_map(|(action, label)| [action.as_str(), label])
            .collect();
        let first = remote.len().min(4);
        actions.splice(0..0, remote[..first].iter().copied());
        actions.extend(&remote[first..]);
    }
    actions
}

/// Summary and body for a notification of another device.
fn remote_text<'a>(app: &'a str, title: &'a str, text: &str, peer: &str) -> (&'a str, String) {
    let summary = [title, app]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or(tr("Notification"));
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
        tr("Unknown caller")
    } else {
        &call.caller
    };
    match call.app.as_str() {
        "" | "Phone" => format!("{caller} · {peer}"),
        app => format!("{caller} ({app}) · {peer}"),
    }
}

/// Calling the portal starts it. If that happens before login, it finds no
/// desktop and stays broken for every app in the session that follows.
async fn portal_ready(bus: &Connection) -> bool {
    let running = async {
        let dbus = DBusProxy::new(bus).await?;
        anyhow::Ok(dbus.name_has_owner(PORTAL.try_into()?).await?)
    };
    if running.await.unwrap_or(false) {
        return true;
    }
    let session = bus
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1/unit/graphical_2dsession_2etarget",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.freedesktop.systemd1.Unit", "ActiveState"),
        )
        .await;
    session.is_ok_and(|reply| {
        let state = reply.body().deserialize::<OwnedVariant>();
        state.is_ok_and(|v| <&str>::try_from(&*v).is_ok_and(|s| s == "active"))
    })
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
        assert_eq!(text("", "", ""), (tr("Notification"), "Pixel".into()));
    }

    #[test]
    fn the_first_three_buttons_matter_most() {
        let buttons = ["a", "b", "c"].map(|s| (s.to_owned(), s.to_uppercase()));
        let ours = ["dismiss", tr("Dismiss"), "mute-app", tr("Mute app here")];
        assert_eq!(arrange(&[]), ours);
        assert_eq!(
            arrange(&buttons[..1]),
            [
                "a",
                "A",
                "mute-app",
                tr("Mute app here"),
                "dismiss",
                tr("Dismiss")
            ]
        );
        let all = arrange(&buttons);
        assert_eq!(
            all[..6],
            ["a", "A", "b", "B", "mute-app", tr("Mute app here")]
        );
        assert_eq!(all[6..], ["dismiss", tr("Dismiss"), "c", "C"]);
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
        assert_eq!(text("Dana", "Phone"), "Dana · Pixel");
        assert_eq!(text("Dana", "Signal"), "Dana (Signal) · Pixel");
        assert_eq!(text("", ""), format!("{} · Pixel", tr("Unknown caller")));
    }
}
