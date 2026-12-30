//! The battery of this computer, as UPower sees it.

use futures_util::StreamExt;
use selo_engine::{Battery, Engine, Event};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use zbus::{Connection, proxy};

/// All batteries of the computer in one, as shown in the panel.
#[proxy(
    interface = "org.freedesktop.UPower.Device",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower/devices/DisplayDevice"
)]
trait Display {
    #[zbus(property, name = "Type")]
    fn kind(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn is_present(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn percentage(&self) -> zbus::Result<f64>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
}

const BATTERY: u32 = 2;
const CHARGING: u32 = 1;

/// Reports the battery while another device shows it, and leaves UPower alone
/// the rest of the time.
pub async fn watch(engine: &Engine) -> zbus::Result<()> {
    let mut events = engine.events();
    loop {
        until(&mut events, || engine.battery_wanted()).await;
        let system = Connection::system().await?;
        let display = DisplayProxy::new(&system).await?;
        let mut level = display.receive_percentage_changed().await;
        let mut state = display.receive_state_changed().await;
        loop {
            engine.set_battery(read(&display).await?);
            tokio::select! {
                changed = level.next() => if changed.is_none() { break; },
                changed = state.next() => if changed.is_none() { break; },
                _ = until(&mut events, || !engine.battery_wanted()) => break,
            }
        }
        engine.set_battery(None);
    }
}

/// Waits for something that changes with the devices, such as whether one of
/// them shows the battery.
pub async fn until(events: &mut Receiver<Event>, met: impl Fn() -> bool) {
    while !met() {
        loop {
            match events.recv().await {
                Ok(Event::PeersChanged) | Err(RecvError::Lagged(_)) => break,
                Ok(_) => {}
                // The engine is gone, and so is this task soon.
                Err(RecvError::Closed) => std::future::pending().await,
            }
        }
    }
}

async fn read(display: &DisplayProxy<'_>) -> zbus::Result<Option<Battery>> {
    // A desktop computer has none, or only that of a UPS.
    if display.kind().await? != BATTERY || !display.is_present().await? {
        return Ok(None);
    }
    Ok(Some(Battery {
        percent: display.percentage().await?.clamp(0.0, 100.0).round() as u8,
        charging: display.state().await? == CHARGING,
    }))
}
