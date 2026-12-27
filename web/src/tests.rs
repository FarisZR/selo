use super::*;
use wire::OfferFile;

#[test]
fn resume_offsets_follow_the_download_order() {
    let mut offer = Offer {
        id: "guest-1".into(),
        files: [7, 0, 8, 1]
            .into_iter()
            .map(|size| OfferFile {
                path: size.to_string(),
                size,
                mtime: None,
            })
            .collect(),
        text: None,
    };
    assert_eq!(total_size(&offer).unwrap(), 16);
    assert_eq!(offsets(&offer, 9), [7, 0, 2, 0]);
    assert_eq!(offsets(&offer, 16), [7, 0, 8, 1]);
    offer.files[3].size = u64::MAX;
    assert!(total_size(&offer).is_err());
    offer.files.clear();
    offer.text = Some("text".into());
    assert!(total_size(&offer).is_err());
}

#[test]
fn link_contains_only_the_version_address_and_secret() -> Result<()> {
    let addr = iroh::EndpointAddr::new(SecretKey::generate().public())
        .with_relay_url("https://relay.example.org/".parse()?);
    let secret = rand::random();
    let link = wire::receive_link(&addr, &secret)?;
    let bytes = data_encoding::BASE64URL_NOPAD
        .decode(link.strip_prefix("selo://receive/").unwrap().as_bytes())?;
    let decoded: (u8, iroh::EndpointAddr, [u8; 16]) = postcard::from_bytes(&bytes)?;
    assert_eq!(decoded, (1, addr, secret));
    Ok(())
}

#[tokio::test]
async fn only_the_same_sender_and_offer_can_resume() -> Result<()> {
    let browser = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN_ONCE.to_vec()])
        .bind()
        .await?;
    let sender = Endpoint::bind(presets::Minimal).await?;
    let (outbound, inbound) = tokio::join!(sender.connect(browser.addr(), b"selo-once/1"), async {
        browser.accept().await.unwrap().await
    });
    let (outbound, inbound) = (outbound?, inbound?);
    let secret = [3; 16];
    let claim = Claim {
        key: browser.secret_key().clone(),
        relay: "https://relay.example.org/".parse()?,
        secret,
        peer: sender.id(),
        offer: serde_json::from_str(r#"{"id":"file-1","files":[{"path":"a","size":5}]}"#)?,
        expires: now() + 60_000,
    };
    // A tab reload restores the original claim from browser storage.
    let saved = serde_json::to_string(&claim)?;
    let other = SecretKey::generate().public();

    for (peer, token, id, accepted) in [
        (sender.id(), secret, "file-1", true),
        (sender.id(), [4; 16], "file-1", false),
        (sender.id(), secret, "file-2", false),
        (other, secret, "file-1", false),
    ] {
        let claim = Claim {
            peer,
            ..serde_json::from_str(&saved)?
        };
        let client = async {
            let (mut send, mut recv) = outbound.open_bi().await?;
            send.write_all(&token).await?;
            match read_msg(&mut recv).await? {
                Msg::Reject { .. } => return anyhow::Ok(false),
                Msg::Ack => {}
                _ => bail!("expected ack"),
            }
            let body = serde_json::json!({
                "type": "offer", "id": id, "files": [{"path": "a", "size": 5}]
            })
            .to_string();
            send.write_all(&(body.len() as u32).to_be_bytes()).await?;
            send.write_all(body.as_bytes()).await?;
            match read_msg(&mut recv).await? {
                Msg::Reject { .. } => Ok(false),
                Msg::Accept { offsets } if offsets == [2] => Ok(true),
                _ => bail!("unexpected reply"),
            }
        };
        let server = async {
            let Ok((mut send, _, offer)) = handshake(&inbound, &secret, Some(&claim)).await else {
                return anyhow::Ok(false);
            };
            reply(
                &mut send,
                Msg::Accept {
                    offsets: offsets(&offer, 2),
                },
            )
            .await?;
            Ok(true)
        };
        let (sent, received) = timeout(Duration::from_secs(5), async {
            tokio::join!(client, server)
        })
        .await?;
        assert_eq!((sent?, received?), (accepted, accepted));
    }
    sender.close().await;
    browser.close().await;
    Ok(())
}
