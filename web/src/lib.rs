//! One browser tab, one authenticated offer. Only the worker touches storage.
use anyhow::{Result, bail, ensure};
use iroh::{
    Endpoint, EndpointId, RelayMode, RelayUrl, SecretKey,
    endpoint::{Connection, ReadError, RecvStream, SendStream, presets},
};
use n0_future::time::{Duration, SystemTime, timeout};
use qrcode::{Color, QrCode};
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

mod wire;
use wire::{ALPN_ONCE, Msg, Offer, RESET_CANCELLED, read_msg, write_msg};

const LIFETIME: Duration = Duration::from_secs(600);
const INVALID: &str = "This code expired or was already used. Ask for a new code.";

#[wasm_bindgen]
extern "C" {
    fn ready(link: &str, modules: &[u8], expires: f64);
    #[wasm_bindgen(catch)]
    fn begin(state: &str) -> Result<f64, JsValue>;
    #[wasm_bindgen(catch)]
    fn append(bytes: &[u8]) -> Result<bool, JsValue>;
    #[wasm_bindgen(catch)]
    fn commit() -> Result<(), JsValue>;
    fn waiting();
    fn discard();
}

// The sender keeps the original address in its queue. Reconnect with the
// same short-lived key and relay, and never issue a second code for them.
#[derive(Serialize, Deserialize)]
struct Claim {
    key: SecretKey,
    relay: RelayUrl,
    secret: [u8; 16],
    peer: EndpointId,
    offer: Offer,
    expires: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn total_size(offer: &Offer) -> Result<u64> {
    ensure!(
        offer.text.is_none() && !offer.files.is_empty(),
        "Choose files to send to this browser."
    );
    ensure!(
        (1..=64).contains(&offer.id.len())
            && offer
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "Invalid transfer."
    );
    ensure!(offer.files.len() <= 1000, "Choose fewer files.");
    let mut total = 0;
    for file in &offer.files {
        ensure!(
            !file.path.is_empty() && file.path.len() <= 4096,
            "Check the file name."
        );
        ensure!(
            file.size <= (1 << 53) - 1 - total,
            "The files are too large."
        );
        total += file.size;
    }
    Ok(total)
}

// The worker stores the stream in order in a single file.
fn offsets(offer: &Offer, mut have: u64) -> Vec<u64> {
    offer
        .files
        .iter()
        .map(|file| {
            let n = have.min(file.size);
            have -= n;
            n
        })
        .collect()
}

async fn reply(send: &mut SendStream, msg: Msg) -> Result<()> {
    write_msg(send, &msg).await?;
    send.finish()?;
    let _ = timeout(Duration::from_secs(5), send.stopped()).await;
    Ok(())
}

async fn reject(send: &mut SendStream, reason: &str) {
    let _ = reply(
        send,
        Msg::Reject {
            reason: reason.into(),
        },
    )
    .await;
}

async fn handshake(
    conn: &Connection,
    secret: &[u8; 16],
    claim: Option<&Claim>,
) -> Result<(SendStream, RecvStream, Offer)> {
    let (mut send, mut recv) = conn.accept_bi().await?;
    let mut presented = [0; 16];
    recv.read_exact(&mut presented).await?;
    if presented != *secret || claim.is_some_and(|c| c.peer != conn.remote_id()) {
        reject(&mut send, INVALID).await;
        bail!("invalid code");
    }
    write_msg(&mut send, &Msg::Ack).await?;
    let Msg::Offer(offer) = read_msg(&mut recv).await? else {
        bail!("expected an offer");
    };
    if claim.is_some_and(|c| c.offer != offer) {
        reject(&mut send, INVALID).await;
        bail!("different offer");
    }
    if let Err(err) = total_size(&offer) {
        reject(&mut send, &err.to_string()).await;
        return Err(err);
    }
    Ok((send, recv, offer))
}

const STORAGE: &str = "Could not save the files. Check free space and try again.";

// Link failures leave the claim and the partial file intact.
async fn transfer(claim: &Claim, send: &mut SendStream, recv: &mut RecvStream) -> Result<bool> {
    let state = serde_json::to_string(claim)?;
    let Ok(have) = begin(&state) else {
        reject(send, STORAGE).await;
        bail!(STORAGE);
    };
    let mut remaining = total_size(&claim.offer)?
        .checked_sub(have as u64)
        .ok_or_else(|| anyhow::anyhow!(STORAGE))?;
    let accept = Msg::Accept {
        offsets: offsets(&claim.offer, have as u64),
    };
    if write_msg(send, &accept).await.is_err() {
        return Ok(false);
    }
    let mut buffer = vec![0; 128 * 1024];
    loop {
        match recv.read(&mut buffer).await {
            Ok(Some(n)) if n as u64 <= remaining => match append(&buffer[..n]) {
                Ok(true) => remaining -= n as u64,
                Ok(false) => {
                    let _ = recv.stop(RESET_CANCELLED);
                    let _ = send.reset(RESET_CANCELLED);
                    bail!("Transfer cancelled.");
                }
                Err(_) => {
                    reject(send, STORAGE).await;
                    bail!(STORAGE);
                }
            },
            Ok(None) if remaining == 0 => break,
            Err(ReadError::Reset(RESET_CANCELLED)) => {
                discard();
                bail!("The sender cancelled the transfer.");
            }
            Ok(Some(_)) => {
                reject(send, INVALID).await;
                discard();
                bail!("The file was larger than expected.");
            }
            _ => return Ok(false),
        }
    }
    if commit().is_err() {
        reject(send, STORAGE).await;
        bail!(STORAGE);
    }
    let _ = reply(send, Msg::Done).await;
    Ok(true)
}

async fn listen(endpoint: &Endpoint, mut claim: Option<Claim>) -> Result<()> {
    timeout(Duration::from_secs(20), endpoint.online())
        .await
        .map_err(|_| {
            anyhow::anyhow!("Could not connect. Check your internet connection and try again.")
        })?;
    let addr = endpoint.addr();
    let relay = addr
        .relay_urls()
        .next()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("Could not connect."))?;
    let (secret, mut expires) = if let Some(c) = &claim {
        (c.secret, c.expires)
    } else {
        let secret = rand::random();
        let link = wire::receive_link(&addr, &secret)?;
        let modules: Vec<_> = QrCode::new(&link)
            .map_err(|_| anyhow::anyhow!("Could not make a QR code."))?
            .into_colors()
            .into_iter()
            .map(|color| u8::from(color == Color::Dark))
            .collect();
        let expires = now() + LIFETIME.as_millis() as u64;
        ready(&link, &modules, expires as f64);
        (secret, expires)
    };

    loop {
        let left = Duration::from_millis(expires.saturating_sub(now()));
        if left.is_zero() {
            bail!("Code expired.");
        }
        let Ok(Some(incoming)) = timeout(left, endpoint.accept()).await else {
            bail!("Code expired.");
        };
        let attempt = async {
            let conn = incoming.await?;
            let (send, recv, offer) = handshake(&conn, &secret, claim.as_ref()).await?;
            anyhow::Ok((conn, send, recv, offer))
        };
        let Ok(Ok((conn, mut send, mut recv, offer))) =
            timeout(Duration::from_secs(15), attempt).await
        else {
            continue;
        };
        if now() >= expires {
            reject(&mut send, INVALID).await;
            bail!("Code expired.");
        }
        let current = claim.get_or_insert_with(|| {
            expires = now() + 86_400_000;
            Claim {
                key: endpoint.secret_key().clone(),
                relay: relay.clone(),
                secret,
                peer: conn.remote_id(),
                offer,
                expires,
            }
        });
        if transfer(current, &mut send, &mut recv).await? {
            return Ok(());
        }
        waiting();
    }
}

#[wasm_bindgen]
pub async fn receive(saved: Option<String>) -> Result<(), JsError> {
    let claim = saved
        .as_deref()
        .map(serde_json::from_str::<Claim>)
        .transpose()?;
    let mut builder = Endpoint::builder(presets::Minimal).alpns(vec![ALPN_ONCE.to_vec()]);
    builder = if let Some(c) = &claim {
        builder
            .secret_key(c.key.clone())
            .relay_mode(RelayMode::custom([c.relay.clone()]))
    } else {
        builder.relay_mode(RelayMode::Default)
    };
    let endpoint = builder.bind().await?;
    let result = listen(&endpoint, claim).await;
    endpoint.close().await;
    result.map_err(|e| JsError::new(&e.to_string()))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
