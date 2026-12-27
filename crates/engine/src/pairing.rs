//! The pairing link shown as a QR code: who to dial, and proof of having seen
//! the screen.

use anyhow::{Context, Result, bail};
use data_encoding::BASE64URL_NOPAD;
use iroh::EndpointAddr;
use serde::{Deserialize, Serialize};

const PREFIX: &str = "selo://pair/";
const VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
pub struct PairLink {
    version: u8,
    pub addr: EndpointAddr,
    pub secret: [u8; 16],
}

impl PairLink {
    pub fn new(addr: EndpointAddr, secret: [u8; 16]) -> Self {
        Self {
            version: VERSION,
            addr,
            secret,
        }
    }

    pub fn encode(&self) -> Result<String> {
        self.encode_as(PREFIX)
    }

    pub fn encode_as(&self, prefix: &str) -> Result<String> {
        Ok(format!(
            "{prefix}{}",
            BASE64URL_NOPAD.encode(&postcard::to_allocvec(self)?)
        ))
    }

    pub fn decode(link: &str) -> Result<Self> {
        Self::decode_as(link, PREFIX)
    }

    pub fn decode_as(link: &str, prefix: &str) -> Result<Self> {
        let data = link
            .trim()
            .strip_prefix(prefix)
            .context("This is not a Selo pairing code")?;
        let bytes = BASE64URL_NOPAD
            .decode(data.as_bytes())
            .context("The pairing code is incomplete")?;
        if bytes.first() != Some(&VERSION) {
            bail!("The other device uses a different version of Selo. Update both and try again");
        }
        postcard::from_bytes(&bytes).context("The pairing code is incomplete")
    }
}
