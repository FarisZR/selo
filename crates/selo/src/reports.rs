//! Only construct a Sentry client after an unexpected failure. No idle worker,
//! automatic integrations, command arguments, panic payloads or transfer data.
use crate::system;
use sentry::protocol::{Event, Exception, Frame, Level, Stacktrace};
use std::{
    panic,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const DSN: &str = "https://413d42be638b9094c765c060dbc8f610@o4511192693014528.ingest.de.sentry.io/4512687544205396";

pub fn available() -> bool {
    !cfg!(test)
        && (!cfg!(debug_assertions)
            || std::env::var("SENTRY_DSN")
                .is_ok_and(|dsn| dsn.parse::<sentry::types::Dsn>().is_ok()))
}

pub fn enabled() -> bool {
    available()
        && matches!(
            system::config_dir().join("no-crash-reports").try_exists(),
            Ok(false)
        )
}

pub fn set_enabled(enabled: bool) -> std::io::Result<()> {
    system::set_marker(&system::config_dir().join("no-crash-reports"), !enabled)
}

pub fn install() {
    if !available() {
        return;
    }
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        previous(info);
        static REPORTED: AtomicBool = AtomicBool::new(false);
        if !enabled() || REPORTED.swap(true, Ordering::Relaxed) {
            return;
        }
        let Some(location) = info.location() else {
            return;
        };
        let report = event("Panic", location.file(), location.line());
        // A panic may already hold a runtime lock. Keep the transport separate.
        if let Ok(sender) = std::thread::Builder::new().spawn(move || send(report)) {
            let _ = sender.join();
        }
    }));
}

fn gui_source(file: &str) -> bool {
    matches!(
        file,
        "main.js" | "bus.js" | "i18n.js" | "reply.js" | "window.js" | "qr.js" | "gtk"
    )
}

pub fn gui_error(file: &str, line: u32) {
    // The session bus is shared with other applications. Never forward their
    // text, and limit unsolicited reports to one per daemon process.
    static REPORTED: AtomicBool = AtomicBool::new(false);
    if !gui_source(file) || line > 99_999 || !enabled() || REPORTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let report = event("GtkError", file, line);
    tokio::task::spawn_blocking(move || send(report));
}

fn event(kind: &'static str, file: &str, line: u32) -> Event<'static> {
    let filename = Path::new(file)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown");
    let frame = Frame {
        filename: Some(filename.to_owned()),
        lineno: (line != 0).then_some(line.into()),
        in_app: Some(true),
        ..Default::default()
    };
    Event {
        level: Level::Fatal,
        exception: vec![Exception {
            ty: kind.into(),
            value: Some(format!("{filename}:{line}")),
            stacktrace: Some(Stacktrace {
                frames: vec![frame],
                ..Default::default()
            }),
            ..Default::default()
        }]
        .into(),
        ..Default::default()
    }
}

fn send(report: Event<'static>) {
    if !enabled() {
        return;
    }
    let dsn = if cfg!(debug_assertions) {
        std::env::var("SENTRY_DSN").unwrap_or_default()
    } else {
        DSN.into()
    };
    let Ok(dsn) = dsn.parse::<sentry::types::Dsn>() else {
        return;
    };
    let options = sentry::ClientOptions::new()
        .transport(sentry::transports::DefaultTransportFactory)
        .default_integrations(false)
        .release(concat!("selo-linux@", env!("CARGO_PKG_VERSION")))
        .environment(if cfg!(debug_assertions) {
            "development"
        } else {
            "production"
        });
    let client = sentry::Client::from_config((dsn, options));
    client.capture_event(report, None);
    client.close(Some(Duration::from_secs(2)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_source_coordinates_go_into_crash_reports() {
        let report = event("Panic", "/home/personal/private-project/src/daemon.rs", 42);
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(serialized.contains("daemon.rs:42"));
        for field in [
            "/home",
            "private-project",
            "server_name",
            "user",
            "request",
            "breadcrumbs",
        ] {
            assert!(!serialized.contains(field), "{serialized}");
        }
    }

    #[test]
    fn gtk_cannot_forward_arbitrary_strings() {
        assert!(gui_source("window.js"));
        assert!(!gui_source("/tmp/window.js"));
        assert!(!gui_source("selo://pair/private"));
        assert!(!gui_source("report.pdf"));
    }
}
