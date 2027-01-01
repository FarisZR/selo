use crate::{CliClient, CliEvent, CliTransfer};
use anyhow::{Result, bail};
use std::{
    collections::HashSet,
    io::{IsTerminal, Write},
    time::{Duration, Instant},
};

const RESUME: &str = "Resumes automatically";

pub fn follow(
    client: &dyn CliClient,
    ids: &[String],
    receiving: bool,
    json: bool,
) -> Result<String> {
    let mut pending: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let live = !json && ids.len() == 1 && std::io::stderr().is_terminal();
    let status = |line: &str| {
        if live {
            eprint!("\r\x1b[K{line}");
            let _ = std::io::stderr().flush();
        }
    };
    let mut waiting = HashSet::new();
    let mut deadline = receiving.then(|| Instant::now() + Duration::from_secs(600));
    let mut successes = Vec::new();
    let mut errors = Vec::new();
    while !pending.is_empty() {
        let timeout =
            deadline.map(|d| d.saturating_duration_since(Instant::now()).as_millis() as u64);
        let event = if timeout == Some(0) {
            CliEvent::Timeout
        } else {
            client.next_event(timeout)?
        };
        let t = match event {
            CliEvent::Paired(_) | CliEvent::Devices => continue,
            CliEvent::Transfer(t) if !pending.contains(t.id.as_str()) => continue,
            CliEvent::Transfer(t) => t,
            CliEvent::Timeout => bail!("Receive code expired. Run selo receive again."),
            CliEvent::Interrupted if receiving => return Ok(String::new()),
            CliEvent::Interrupted => bail!("Stopped waiting. Pending transfers remain queued."),
        };
        deadline = None;
        let name = if t.device_name.is_empty() {
            "Guest"
        } else {
            &t.device_name
        };
        match t.phase.as_str() {
            "connecting" if !waiting.contains(&t.id) => status(&format!("Connecting to {name}…")),
            "waiting" if waiting.insert(t.id.clone()) => {
                let mut line = format!("Waiting for {name}. {RESUME}.");
                if !receiving {
                    line.push_str(" Ctrl+C leaves it queued.");
                }
                if live {
                    status(&line);
                } else {
                    eprintln!("{line}");
                }
            }
            "active" => {
                waiting.remove(&t.id);
                if live {
                    status(&active_progress(&t));
                }
            }
            "done" | "failed" | "cancelled" => {
                status("");
                pending.remove(t.id.as_str());
                match t.phase.as_str() {
                    "done" if t.incoming => successes.push(
                        t.text
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| format!("Received {}", t.title)),
                    ),
                    "done" => successes.push(format!("Sent to {name}")),
                    "cancelled" => errors.push(format!("Cancelled for {name}")),
                    _ => errors.push(format!("{name}: {}", t.error)),
                }
            }
            _ => {}
        }
    }
    report(successes, errors, json)
}

pub(super) fn transfer_line(t: &CliTransfer) -> String {
    let mut line = format!("{}  {}  {}  {}", t.id, t.phase, t.device_name, t.title);
    match t.phase.as_str() {
        "active" => line += &format!("  {}", active_progress(t)),
        "waiting" => line += &format!("  {RESUME}"),
        _ => {}
    }
    line
}

fn active_progress(t: &CliTransfer) -> String {
    let mut line = match t.bytes_total {
        0 if t.incoming => "Receiving…".into(),
        0 => "Sending…".into(),
        total => format!(
            "{}% of {}",
            u128::from(t.bytes_done) * 100 / u128::from(total),
            size(total)
        ),
    };
    if let Some(rate) = t.bytes_per_second {
        line += &format!(" · {}/s", size(rate));
    }
    if let Some(seconds) = t.seconds_remaining {
        line += &format!(" · {} left", duration(seconds));
    }
    line
}

fn duration(seconds: u64) -> String {
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    if minutes < 60 {
        format!("{minutes}:{seconds:02}")
    } else {
        format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60)
    }
}

fn report(mut successes: Vec<String>, errors: Vec<String>, json: bool) -> Result<String> {
    if !errors.is_empty() {
        if json {
            bail!("{}", errors.join("\n"));
        }
        successes.extend(errors);
        bail!("{}", successes.join("\n"));
    }
    Ok(successes.join("\n"))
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

#[test]
fn live_and_listed_progress_use_optional_estimates() {
    let mut t = CliTransfer {
        id: "1".into(),
        device_id: "2".into(),
        device_name: "Phone".into(),
        incoming: false,
        phase: "active".into(),
        bytes_done: 1_000_000,
        bytes_total: 4_000_000,
        title: "Video".into(),
        error: String::new(),
        text: Some("private".into()),
        bytes_per_second: None,
        seconds_remaining: None,
    };
    assert_eq!(active_progress(&t), "25% of 4.0 MB");
    let json = serde_json::to_value(&t).unwrap();
    for key in ["bytesPerSecond", "secondsRemaining", "text"] {
        assert!(json.get(key).is_none());
    }
    t.bytes_per_second = Some(500_000);
    t.seconds_remaining = Some(6);
    let json = serde_json::to_value(&t).unwrap();
    assert_eq!(json["bytesPerSecond"], 500_000);
    assert_eq!(json["secondsRemaining"], 6);
    assert_eq!(
        transfer_line(&t),
        "1  active  Phone  Video  25% of 4.0 MB · 500.0 kB/s · 0:06 left"
    );
    t.phase = "waiting".into();
    assert_eq!(
        transfer_line(&t),
        "1  waiting  Phone  Video  Resumes automatically"
    );
    t.phase = "done".into();
    assert_eq!(transfer_line(&t), "1  done  Phone  Video");
}

#[test]
fn duration_includes_hours_only_when_needed() {
    assert_eq!(duration(3599), "59:59");
    assert_eq!(duration(3600), "1:00:00");
    assert_eq!(duration(3661), "1:01:01");
}

#[test]
fn partial_delivery_reports_both_recipients_and_fails() {
    let send = |json| {
        report(
            vec!["Sent to Laptop".into()],
            vec!["Phone: full".into()],
            json,
        )
        .unwrap_err()
        .to_string()
    };
    assert_eq!(send(false), "Sent to Laptop\nPhone: full");
    assert_eq!(send(true), "Phone: full");
}
