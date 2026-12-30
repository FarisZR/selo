//! Media players through MPRIS, both ways: the ones of this computer for other
//! devices, and what plays on those as players that every Linux desktop, media
//! key and `playerctl` already knows how to show and control.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use futures_util::{FutureExt, StreamExt, stream};
use selo_engine::{EndpointId, Engine, Event, Media, MediaAction, MediaControl};
use tokio::sync::{broadcast::error::RecvError, watch::Receiver, watch::Sender};
use tracing::{debug, warn};
use zbus::{
    Connection, MatchRule, MessageStream, OwnedVariant, Variant,
    fdo::{self, DBusProxy},
    interface,
    message::Type,
    object_server::SignalEmitter,
    wire::ObjectPath,
};

use crate::{battery::until, bus};

pub const PREFIX: &str = "org.mpris.MediaPlayer2.";
pub const PATH: &str = "/org/mpris/MediaPlayer2";
pub const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// Players that stand for one elsewhere. Passing them on would show every
/// device its own player again.
const STAND_INS: [&str; 4] = ["selo.", "kdeconnect.", "GSConnect.", "playerctld"];

/// A new track changes several properties, one after the other.
const SETTLE: Duration = Duration::from_millis(150);
const ANSWER: Duration = Duration::from_secs(2);
const JUMP_MS: u64 = 2_000;

type Properties = HashMap<String, OwnedVariant>;

/// Whether `name` is a player of this computer itself.
pub fn is_local(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|name| !STAND_INS.iter().any(|other| name.starts_with(other)))
}

/// Reports what plays here while another device shows it, and `busy` while
/// this one shows another. Leaves the players alone the rest of the time.
pub async fn watch(engine: &Engine, bus: &Connection, busy: &Sender<bool>) -> zbus::Result<()> {
    let wanted = || engine.media_wanted() || engine.peers().iter().any(|p| p.media.is_some());
    let mut events = engine.events();
    let mut recent = Vec::new();
    loop {
        until(&mut events, wanted).await;
        let owners = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")
            .interface("org.freedesktop.DBus")
            .member("NameOwnerChanged")
            .arg0ns(ROOT)
            .build()?;
        let states = MatchRule::builder()
            .msg_type(Type::Signal)
            .path(PATH)
            .build()?;
        let mut changes = stream::select(
            MessageStream::for_match_rule(owners, bus, None).await?,
            MessageStream::for_match_rule(states, bus, None).await?,
        );
        loop {
            let media = current(bus, &mut recent).await?;
            tell(busy, media.as_ref().is_some_and(|m| m.playing));
            engine.set_media(media);
            tokio::select! {
                change = changes.next() => if change.is_none() { break; },
                _ = until(&mut events, || !wanted()) => break,
            }
            tokio::time::sleep(SETTLE).await;
            while let Some(Some(_)) = changes.next().now_or_never() {}
        }
        tell(busy, false);
        engine.set_media(None);
    }
}

fn tell(busy: &Sender<bool>, now: bool) {
    busy.send_if_modified(|was| std::mem::replace(was, now) != now);
}

/// The player that started last, or that stopped last if all are quiet.
/// `recent` keeps their order, and whether they played, between calls.
async fn current(
    bus: &Connection,
    recent: &mut Vec<(String, bool)>,
) -> zbus::Result<Option<Media>> {
    let names = DBusProxy::new(bus).await?.list_names().await?;
    let mut players = HashMap::new();
    for name in names.iter().map(|n| n.as_str()).filter(|n| is_local(n)) {
        // A player that hangs must not hide the others.
        match tokio::time::timeout(ANSWER, read(bus, name)).await {
            Ok(Ok(Some(media))) => drop(players.insert(name.to_owned(), media)),
            Ok(Ok(None)) => {}
            Ok(Err(e)) => debug!("could not read {name}: {e}"),
            Err(_) => debug!("{name} does not answer"),
        }
    }
    let playing = players.iter().map(|(name, m)| (name.as_str(), m.playing));
    Ok(choose(recent, playing.collect()).and_then(|name| players.remove(&name)))
}

fn choose(recent: &mut Vec<(String, bool)>, players: HashMap<&str, bool>) -> Option<String> {
    recent.retain(|(name, _)| players.contains_key(name.as_str()));
    for &name in players.keys() {
        if !recent.iter().any(|(known, _)| known == name) {
            recent.push((name.to_owned(), false));
        }
    }
    // Whoever paused the last one wants to go on with that.
    recent.sort_by_key(|(name, played)| match (*played, players[name.as_str()]) {
        (false, true) => 0,
        (true, false) => 1,
        _ => 2,
    });
    for (name, playing) in recent.iter_mut() {
        *playing = players[name.as_str()];
    }
    let playing = recent.iter().find(|(_, playing)| *playing);
    playing.or(recent.first()).map(|(name, _)| name.clone())
}

async fn properties(bus: &Connection, player: &str, interface: &str) -> zbus::Result<Properties> {
    bus.call_method(
        Some(player),
        PATH,
        Some(PROPERTIES),
        "GetAll",
        &(interface,),
    )
    .await?
    .body()
    .deserialize()
}

async fn read(bus: &Connection, player: &str) -> zbus::Result<Option<Media>> {
    let state = properties(bus, player, PLAYER).await?;
    let app = properties(bus, player, ROOT).await?;
    Ok(describe(player, &app, &state))
}

fn describe(player: &str, app: &Properties, state: &Properties) -> Option<Media> {
    let playing = match text(state.get("PlaybackStatus")?).as_str() {
        "Playing" => true,
        "Paused" => false,
        // Stopped: there is nothing to go on with.
        _ => return None,
    };
    let track: Properties = state
        .get("Metadata")
        .and_then(|v| v.clone().try_into().ok())
        .unwrap_or_default();
    let track_text = |key: &str| track.get(key).map(|v| text(v)).unwrap_or_default();
    let flag = |key: &str| {
        state
            .get(key)
            .is_some_and(|v| matches!(**v, Variant::Bool(true)))
    };
    let control = flag("CanControl");
    Some(Media {
        player: player.to_owned(),
        app: app.get("Identity").map(|v| text(v)).unwrap_or_default(),
        title: track_text("xesam:title"),
        artist: track_text("xesam:artist"),
        playing,
        position_ms: state.get("Position").and_then(|v| millis(v)),
        duration_ms: track
            .get("mpris:length")
            .and_then(|v| millis(v))
            .filter(|&length| length > 0),
        rate: match state.get("Rate").map(|v| &**v) {
            Some(&Variant::F64(rate)) => rate,
            _ => 1.0,
        },
        can_toggle: control && flag(if playing { "CanPause" } else { "CanPlay" }),
        can_next: control && flag("CanGoNext"),
        can_previous: control && flag("CanGoPrevious"),
        can_seek: control && flag("CanSeek"),
    })
}

/// One text, or several artists in a list.
fn text(value: &Variant<'_>) -> String {
    match value {
        Variant::Str(s) => s.to_string(),
        Variant::Array(all) => all.iter().map(text).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

/// MPRIS counts microseconds in an `x`, but not every player keeps to that.
fn millis(value: &Variant<'_>) -> Option<u64> {
    let micros = match *value {
        Variant::I64(n) => n,
        Variant::U64(n) => n.try_into().ok()?,
        Variant::I32(n) => n.into(),
        Variant::U32(n) => n.into(),
        Variant::F64(n) => n as i64,
        _ => return None,
    };
    u64::try_from(micros).ok().map(|n| n / 1000)
}

/// Presses a button of a player here for another device.
pub async fn press(bus: &Connection, control: &MediaControl) -> zbus::Result<()> {
    let player = Some(control.player.as_str());
    let method = match control.action {
        MediaAction::Play => "Play",
        MediaAction::Pause => "Pause",
        MediaAction::Next => "Next",
        MediaAction::Previous => "Previous",
        MediaAction::Seek { position_ms } => {
            let to = i64::try_from(position_ms.saturating_mul(1000)).unwrap_or(i64::MAX);
            return seek(bus, &control.player, to).await;
        }
    };
    bus.call_method(player, PATH, Some(PLAYER), method, &())
        .await?;
    Ok(())
}

async fn seek(bus: &Connection, player: &str, to: i64) -> zbus::Result<()> {
    let state = properties(bus, player, PLAYER).await?;
    let metadata = state.get("Metadata").cloned();
    let track = metadata
        .and_then(|v| Properties::try_from(v).ok())
        .and_then(|track| ObjectPath::try_from(text_or_path(track.get("mpris:trackid")?)).ok())
        .filter(|track| track.as_str() != "/org/mpris/MediaPlayer2/TrackList/NoTrack");
    let (player, call) = (Some(player), Some(PLAYER));
    if let Some(track) = track {
        bus.call_method(player, PATH, call, "SetPosition", &(track, to))
            .await?;
    } else {
        // Without a track it only moves by an offset.
        let from = state.get("Position").and_then(|v| millis(v));
        let offset = to.saturating_sub(micros(from));
        bus.call_method(player, PATH, call, "Seek", &(offset,))
            .await?;
    }
    Ok(())
}

fn text_or_path(value: &Variant<'_>) -> String {
    match value {
        Variant::ObjectPath(path) => path.to_string(),
        other => text(other),
    }
}

/// Offers what plays on other devices as players of this desktop. Desktops
/// give the media keys to a player that appears, even if it is paused, and
/// leave them there while it plays. So what plays here goes first: another
/// device then steps back behind it, or away until it plays again.
pub async fn show(engine: &Engine, mut busy: Receiver<bool>) {
    let mut events = engine.events();
    let mut shown: HashMap<EndpointId, Shown> = HashMap::new();
    let mut away = HashSet::new();
    let mut was_busy = false;
    loop {
        let is_busy = *busy.borrow_and_update();
        let mut gone = std::mem::take(&mut shown);
        if is_busy && !was_busy {
            for (_, player) in gone.drain() {
                player.close().await;
            }
        }
        was_busy = is_busy;
        for peer in engine.peers() {
            if peer.media.as_ref().is_some_and(|m| m.playing) {
                away.remove(&peer.id);
            } else if is_busy {
                away.insert(peer.id);
            }
            let Some(media) = peer.media.filter(|_| !away.contains(&peer.id)) else {
                continue;
            };
            let known = match gone.remove(&peer.id) {
                Some(mut known) => known.update(media).await.map(|()| known),
                None => Shown::new(engine, peer.id, media).await,
            };
            match known {
                Ok(known) => drop(shown.insert(peer.id, known)),
                Err(e) => warn!("could not show what plays on {}: {e}", peer.name),
            }
        }
        for (_, player) in gone {
            player.close().await;
        }
        loop {
            tokio::select! {
                changed = busy.changed() => match changed {
                    Ok(()) => break,
                    Err(_) => return,
                },
                event = events.recv() => match event {
                    Ok(Event::PeersChanged) | Err(RecvError::Lagged(_)) => break,
                    Ok(_) => {}
                    Err(RecvError::Closed) => return,
                },
            }
        }
    }
}

/// Every player has the same path, so each needs a connection of its own.
struct Shown {
    bus: Connection,
    name: String,
    media: Media,
    since: Instant,
}

impl Shown {
    async fn new(engine: &Engine, peer: EndpointId, media: Media) -> zbus::Result<Self> {
        let remote = || Remote {
            engine: engine.clone(),
            peer,
        };
        let name = format!("{PREFIX}selo.d{}", &peer.to_string()[..16]);
        let bus = bus::session_builder()
            .serve_at(PATH, Root(remote()))
            .serve_at(PATH, remote())
            .name(name.as_str())
            .build()
            .await?;
        Ok(Self {
            bus,
            name,
            media,
            since: Instant::now(),
        })
    }

    /// The name is free again afterwards, for the next connection.
    async fn close(self) {
        let _ = self.bus.release_name(self.name.as_str()).await;
        let _ = self.bus.close().await;
    }

    async fn update(&mut self, media: Media) -> zbus::Result<()> {
        let mut expected = self.media.clone();
        if let Some(position) = &mut expected.position_ms
            && expected.playing
        {
            *position += (self.since.elapsed().as_millis() as f64 * expected.rate) as u64;
        }
        let jumped = match (media.position_ms, expected.position_ms) {
            (Some(now), Some(expected)) => now.abs_diff(expected) >= JUMP_MS,
            (now, _) => now.is_some(),
        };
        expected.position_ms = media.position_ms;
        let server = self.bus.object_server();
        let player = server.interface::<_, Remote>(PATH).await?;
        let to = player.signal_emitter();
        if expected != media {
            let state = player.get().await;
            state.metadata_changed(to).await?;
            state.playback_status_changed(to).await?;
            state.rate_changed(to).await?;
            state.can_play_changed(to).await?;
            state.can_pause_changed(to).await?;
            state.can_go_next_changed(to).await?;
            state.can_go_previous_changed(to).await?;
            state.can_seek_changed(to).await?;
        }
        if expected.app != media.app {
            let root = server.interface::<_, Root>(PATH).await?;
            root.get().await.identity_changed(to).await?;
        }
        if jumped {
            Remote::seeked(to, micros(media.position_ms)).await?;
        }
        self.media = media;
        self.since = Instant::now();
        Ok(())
    }
}

fn micros(millis: Option<u64>) -> i64 {
    i64::try_from(millis.unwrap_or_default().saturating_mul(1000)).unwrap_or(i64::MAX)
}

struct Remote {
    engine: Engine,
    peer: EndpointId,
}

impl Remote {
    fn media(&self) -> Option<Media> {
        let peers = self.engine.peers().into_iter();
        peers.filter(|p| p.id == self.peer).find_map(|p| p.media)
    }

    fn can(&self, what: impl Fn(Media) -> bool) -> bool {
        self.media().is_some_and(what)
    }

    async fn press(&self, action: MediaAction) -> fdo::Result<()> {
        self.engine
            .control_media(self.peer, action)
            .await
            .map_err(|e| fdo::Error::Failed(e.to_string()))
    }
}

struct Root(Remote);

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}

    fn quit(&self) {}

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    /// Desktops show the name of `DesktopEntry` instead if there is one, and
    /// nobody could tell which device this is.
    #[zbus(property)]
    fn identity(&self) -> String {
        let peers = self.0.engine.peers().into_iter();
        let Some(peer) = peers.into_iter().find(|p| p.id == self.0.peer) else {
            return String::new();
        };
        match peer.media.map(|m| m.app).unwrap_or_default().as_str() {
            "" => peer.name,
            app => format!("{app} · {}", peer.name),
        }
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Remote {
    async fn play(&self) -> fdo::Result<()> {
        self.press(MediaAction::Play).await
    }

    async fn pause(&self) -> fdo::Result<()> {
        self.press(MediaAction::Pause).await
    }

    async fn play_pause(&self) -> fdo::Result<()> {
        let playing = self.can(|m| m.playing);
        self.press(if playing {
            MediaAction::Pause
        } else {
            MediaAction::Play
        })
        .await
    }

    async fn stop(&self) -> fdo::Result<()> {
        self.press(MediaAction::Pause).await
    }

    async fn next(&self) -> fdo::Result<()> {
        self.press(MediaAction::Next).await
    }

    async fn previous(&self) -> fdo::Result<()> {
        self.press(MediaAction::Previous).await
    }

    async fn seek(&self, offset: i64) -> fdo::Result<()> {
        let to = self.position().saturating_add(offset).max(0) as u64 / 1000;
        self.press(MediaAction::Seek { position_ms: to }).await
    }

    async fn set_position(&self, _track: ObjectPath<'_>, position: i64) -> fdo::Result<()> {
        let position_ms = position.max(0) as u64 / 1000;
        self.press(MediaAction::Seek { position_ms }).await
    }

    fn open_uri(&self, _uri: &str) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported("Open it on the device".into()))
    }

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &'static str {
        match self.media() {
            Some(m) if m.playing => "Playing",
            Some(_) => "Paused",
            None => "Stopped",
        }
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<&'static str, Variant<'static>> {
        let Some(media) = self.media() else {
            return HashMap::new();
        };
        let track = ObjectPath::from_static_str_unchecked("/io/github/fariszr/Selo/Track");
        let mut all = HashMap::from([
            ("mpris:trackid", Variant::from(track)),
            ("xesam:title", media.title.into()),
        ]);
        if !media.artist.is_empty() {
            all.insert("xesam:artist", vec![media.artist].into());
        }
        if media.duration_ms.is_some() {
            all.insert("mpris:length", micros(media.duration_ms).into());
        }
        all
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        micros(self.media().and_then(|m| m.position_ms))
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        self.media().map_or(1.0, |m| m.rate)
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.can(|m| m.can_toggle)
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.can(|m| m.can_toggle)
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.can(|m| m.can_next)
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.can(|m| m.can_previous)
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.can(|m| m.can_seek)
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_that_started_last_is_the_one_to_pause() {
        let mut recent = Vec::new();
        let mut choose = |players: &[(&str, bool)]| {
            super::choose(&mut recent, players.iter().copied().collect()).unwrap_or_default()
        };
        assert_eq!(choose(&[]), "");
        assert_eq!(choose(&[("music", true), ("video", false)]), "music");
        assert_eq!(choose(&[("music", true), ("video", true)]), "video");
        // Silence needs both of them paused, one after the other.
        assert_eq!(choose(&[("music", true), ("video", false)]), "music");
        assert_eq!(choose(&[("music", false), ("video", false)]), "music");
        // The other way round, and both at once.
        assert_eq!(choose(&[("music", true), ("video", true)]).len(), 5);
        assert_eq!(choose(&[("music", false), ("video", true)]), "video");
        assert_eq!(choose(&[("music", false), ("video", false)]), "video");
        assert_eq!(choose(&[("music", true), ("video", false)]), "music");
        assert_eq!(choose(&[("music", true), ("video", true)]), "video");
        assert_eq!(choose(&[("music", false), ("video", false)]), "video");
        assert_eq!(choose(&[("music", false)]), "music");
    }

    #[test]
    fn stand_ins_for_other_devices_are_not_passed_on() {
        assert!(is_local("org.mpris.MediaPlayer2.firefox.instance_1_23"));
        assert!(!is_local("org.mpris.MediaPlayer2.selo.d0123"));
        assert!(!is_local("org.mpris.MediaPlayer2.kdeconnect.mpris_1"));
        assert!(!is_local("org.mpris.MediaPlayer2.playerctld"));
        assert!(!is_local("org.example.Player"));
    }
}
