use crate::{Engine, Event, Network, engine::Inner};
use anyhow::{Result, ensure};
use iroh::{RelayMode, RelayUrl, Watcher};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct RelayHealth {
    limited: u64,
    last: Option<(Instant, String)>,
}

const UNREACHABLE: &str = "Cannot reach the relay. Devices on this network may still connect.";
const LIMITED: &str = "The relay is limiting transfer speed. Transfers may take longer.";

impl Inner {
    pub async fn watch_relay(self: std::sync::Arc<Self>) {
        let mut status = self.endpoint.home_relay_status();
        let mut offline_since = None;
        loop {
            let current = status.get();
            let selected = self.store.lock().unwrap().state.relay.clone();
            let relevant = |url: &RelayUrl| match &self.config.network {
                Network::Internet { relays } if !relays.is_empty() => relays.contains(url),
                _ => selected.as_ref().is_none_or(|s| s == url),
            };
            let online = current
                .iter()
                .any(|r| relevant(r.url()) && r.is_connected());
            // Relay selection itself can fail before iroh has a connection
            // error to report. Arm one deadline only while disconnected.
            let mut deadline = None;
            if online {
                offline_since = None;
                let mut health = self.relay.lock().unwrap();
                if health.last.as_ref().is_some_and(|(_, msg)| msg != LIMITED) {
                    health.last = None;
                }
            } else {
                let since = *offline_since.get_or_insert_with(tokio::time::Instant::now);
                let until = since + Duration::from_secs(8);
                if current
                    .iter()
                    .any(|r| relevant(r.url()) && r.is_protocol_incompatible())
                {
                    self.warn_relay("The relay requires a newer version of Selo.");
                } else if current
                    .iter()
                    .any(|r| relevant(r.url()) && r.auth_denied_reason().is_some())
                {
                    self.warn_relay("The relay refused the connection. Check your relay settings.");
                } else if until <= tokio::time::Instant::now() {
                    self.warn_relay(UNREACHABLE);
                } else {
                    deadline = Some(until);
                }
            }
            tokio::select! {
                _ = self.shutdown.cancelled() => break,
                _ = self.relay_changed.notified() => offline_since = None,
                update = status.updated() => if update.is_err() { break },
                _ = async { if let Some(at) = deadline { tokio::time::sleep_until(at).await; } }, if deadline.is_some() => {},
            }
        }
    }

    // iroh reports throttling once per connection via a counter, separately
    // from its home relay connection status. Check it on transfer activity.
    pub fn check_relay(&self) {
        if matches!(self.config.network, Network::Local) {
            return;
        }
        let count = self.endpoint.metrics().socket.relay_conns_ratelimited.get();
        let mut health = self.relay.lock().unwrap();
        if count > health.limited {
            health.limited = count;
            drop(health);
            self.warn_relay(LIMITED);
        }
    }

    fn warn_relay(&self, message: &str) {
        let mut health = self.relay.lock().unwrap();
        if health.last.as_ref().is_some_and(|(when, previous)| {
            previous == message && (message != LIMITED || when.elapsed() < Duration::from_secs(60))
        }) {
            return;
        }
        health.last = Some((Instant::now(), message.to_owned()));
        let _ = self.events.send(Event::RelayWarning(message.to_owned()));
    }
}

pub(crate) fn mode(url: Option<RelayUrl>) -> RelayMode {
    match url {
        None => RelayMode::Default,
        Some(url) => RelayMode::custom([url]),
    }
}

fn parse(input: &str) -> Result<Option<RelayUrl>> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    let url: RelayUrl = input
        .parse()
        .map_err(|_| anyhow::anyhow!("Enter a relay URL such as https://relay.example.org"))?;
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "Use an HTTPS relay address without a path or credentials"
    );
    Ok(Some(url))
}

impl Engine {
    /// An empty address selects the public relays. An explicit service
    /// configuration (SELO_RELAY) takes priority over the saved preference.
    pub fn relay_url(&self) -> String {
        if let Network::Internet { relays } = &self.inner.config.network
            && let Some(url) = relays.first()
        {
            return url.to_string();
        }
        self.inner
            .store
            .lock()
            .unwrap()
            .state
            .relay
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default()
    }

    pub async fn set_relay_url(&self, input: &str) -> Result<()> {
        ensure!(
            matches!(&self.inner.config.network, Network::Internet { relays } if relays.is_empty()),
            "The service controls this relay. Clear SELO_RELAY to change it here."
        );
        let next = parse(input)?;
        let _change = self.inner.relay_change.lock().await;
        let previous = {
            let mut store = self.inner.store.lock().unwrap();
            if store.state.relay == next {
                return Ok(());
            }
            let old = std::mem::replace(&mut store.state.relay, next.clone());
            if let Err(err) = store.save() {
                store.state.relay = old;
                return Err(err);
            }
            old
        };
        let relays = mode(next).relay_map();
        let endpoint = &self.inner.endpoint;
        for config in relays.relays::<Vec<_>>() {
            endpoint.insert_relay(config.url.clone(), config).await;
        }
        for url in mode(previous).relay_map().urls::<Vec<_>>() {
            if !relays.contains(&url) {
                endpoint.remove_relay(&url).await;
            }
        }
        self.inner.relay.lock().unwrap().last = None;
        self.inner.relay_changed.notify_one();
        self.network_changed().await;
        self.inner.check_relay();
        Ok(())
    }

    pub fn relay_warning(&self) -> Option<String> {
        self.inner.check_relay();
        self.inner
            .relay
            .lock()
            .unwrap()
            .last
            .as_ref()
            .filter(|(at, msg)| msg != LIMITED || at.elapsed() < Duration::from_secs(60))
            .map(|(_, s)| s.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, DeviceKind};

    #[test]
    fn validates_relay_addresses() {
        assert_eq!(parse(" ").unwrap(), None);
        assert_eq!(
            parse(" https://relay.example.org:8443 ")
                .unwrap()
                .unwrap()
                .port(),
            Some(8443)
        );
        for bad in [
            "http://example.org",
            "https://user:pw@relay.example.org/",
            "garbage",
            "https://example.org/some/path",
            "https://example.org/#foo",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn reports_throttling_once_and_exposes_recent_warning() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::start(Config {
            data_dir: dir.path().join("data"),
            download_dir: dir.path().join("in"),
            default_name: "Phone".into(),
            kind: DeviceKind::Phone,
            receives: ["file", "text", "clipboard", "notification", "call"]
                .map(Into::into)
                .into(),
            mark: None,
            network: Network::Internet {
                relays: vec!["https://127.0.0.1:1/".parse().unwrap()],
            },
            resident: false,
        })
        .await
        .unwrap();
        let mut events = engine.events();
        engine
            .inner
            .endpoint
            .metrics()
            .socket
            .relay_conns_ratelimited
            .inc();
        engine.inner.check_relay();
        let warning = engine.relay_warning().unwrap();
        assert!(warning.contains("limiting"));
        assert!(matches!(events.try_recv(), Ok(Event::RelayWarning(s)) if s == warning));
        assert!(events.try_recv().is_err());
        engine.shutdown().await;
    }
}
