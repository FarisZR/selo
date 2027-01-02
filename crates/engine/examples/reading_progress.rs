//! cargo run -p selo-engine --example reading_progress

use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use selo_engine::{Config, DataBody, DeviceKind, Engine, Event, Network, Phase};
use serde::{Deserialize, Serialize};

const PROGRESS: &str = "org.example.reader.progress.v1";

#[derive(Serialize, Deserialize)]
struct Progress {
    book: String,
    chapter: u32,
}

fn config(root: &Path, name: &str, kind: DeviceKind) -> Config {
    let home = root.join(name);
    Config {
        data_dir: home.join("data"),
        download_dir: home.join("downloads"),
        default_name: name.into(),
        kind,
        receives: vec![PROGRESS.into()],
        mark: None,
        network: Network::Local,
        resident: false,
    }
}

async fn share(reader: &Engine, laptop: &Engine, root: &Path) -> Result<()> {
    let peer = reader.pair(&laptop.start_pairing().await?).await?;
    ensure!(peer.receives.contains(PROGRESS), "No reading app on laptop");

    let progress = Progress {
        book: "The Odyssey".into(),
        chapter: 3,
    };
    let mut events = reader.events();
    let id = reader.send_data(peer.id, PROGRESS, &serde_json::to_vec(&progress)?)?;
    loop {
        if let Event::Transfer(t) = events.recv().await?
            && t.id == id
            && t.phase.is_final()
        {
            ensure!(t.phase == Phase::Done, "Delivery failed: {:?}", t.error);
            break;
        }
    }

    // Delivery succeeded. The laptop can process its inbox later.
    let item = laptop.next_data().await.context("Laptop stopped")?;
    ensure!(item.peer == reader.id() && item.capability == PROGRESS);
    let saved: Progress = match item.payload {
        DataBody::Bytes(bytes) => serde_json::from_slice(&bytes)?,
        DataBody::File(path) => {
            serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(path)?))?
        }
    };
    ensure!(saved.chapter > 0 && !saved.book.is_empty());
    std::fs::write(
        root.join("laptop/progress.json"),
        serde_json::to_vec(&saved)?,
    )?;
    laptop.acknowledge_data(item.peer, &item.capability, &item.id)?;
    println!("{} · chapter {}", saved.book, saved.chapter);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path();
    let reader = Engine::start(config(root, "reader", DeviceKind::Tablet)).await?;
    let laptop = Engine::start(config(root, "laptop", DeviceKind::Laptop)).await?;
    let result = tokio::time::timeout(Duration::from_secs(30), share(&reader, &laptop, root)).await;
    reader.shutdown().await;
    laptop.shutdown().await;
    result?
}
