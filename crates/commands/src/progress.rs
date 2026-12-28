use crate::{CliClient, CliEvent};
use anyhow::{Result, bail};
use std::{
    collections::HashSet,
    io::{IsTerminal, Write},
    time::{Duration, Instant},
};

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
                let line = format!("Waiting for {name}. Ctrl+C leaves it queued");
                if live {
                    status(&line);
                } else {
                    eprintln!("{line}");
                }
            }
            "active" if live => {
                let total = t.bytes_total.max(1);
                status(&format!(
                    "{}% of {}",
                    u128::from(t.bytes_done) * 100 / u128::from(total),
                    size(total)
                ));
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
