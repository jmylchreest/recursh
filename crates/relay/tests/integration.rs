//! End-to-end loopback integration tests for `recursh-relay`.

#![allow(clippy::unwrap_used, clippy::too_many_lines, deprecated)]

use base64ct::{Base64, Encoding};
use recursh_relay::{Config, server::start_server};
use recursh_relay_proto::{
    ClientMessage, PakeRole, PakeSession, PakeStart, PowAction, ServerMessage, TransportSecret,
    tls::cert_spki_pin,
    wire::{decode_frame, encode_frame},
};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::TlsConnector;

fn test_config(mailbox_dir: std::path::PathBuf) -> Config {
    Config {
        quic_listen: "127.0.0.1:0".parse().unwrap(),
        tcp_listen: Some("127.0.0.1:0".parse().unwrap()),
        mailbox_dir: Some(mailbox_dir),
        mailbox_max_bytes: 1024 * 1024,
        mailbox_topic_bytes: 256 * 1024,
        pow_min_bits: 4,
        pow_max_bits: 8,
        idle_timeout: Duration::from_secs(10),
        ..Config::default()
    }
}

fn client_tls(expected_pin: Option<String>) -> Arc<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(TestPinVerifier {
            expected_pin,
            provider,
        }))
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"recursh-relay-v1".to_vec()];
    Arc::new(cfg)
}

#[derive(Debug)]
struct TestPinVerifier {
    expected_pin: Option<String>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for TestPinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if let Some(expected) = &self.expected_pin {
            let actual = cert_spki_pin(end_entity.as_ref())
                .ok_or_else(|| rustls::Error::General("no spki".into()))?;
            if actual != *expected {
                return Err(rustls::Error::General("pin mismatch".into()));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

async fn connect_tcp(
    addr: SocketAddr,
    pin: Option<String>,
) -> tokio_rustls::client::TlsStream<TcpStream> {
    let tcp = TcpStream::connect(addr).await.unwrap();
    let connector = TlsConnector::from(client_tls(pin));
    connector
        .connect(ServerName::try_from("127.0.0.1".to_owned()).unwrap(), tcp)
        .await
        .unwrap()
}

async fn send_recv<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    msg: &ClientMessage,
) -> ServerMessage {
    let framed = encode_frame(msg).unwrap();
    stream.write_all(&framed).await.unwrap();
    stream.flush().await.unwrap();
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await.unwrap();
    let len = u32::from_be_bytes(len_buf) as usize;
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf).await.unwrap();
    decode_frame(&buf).unwrap()
}

#[tokio::test]
async fn quic_reflect_announce_discover_and_tls_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let server = start_server(test_config(dir.path().to_path_buf()))
        .await
        .unwrap();
    let pin = server.spki_pin.clone();
    let quic_addr = server.quic_addr;
    let tcp_addr = server.tcp_addr.unwrap();

    // QUIC reflect check.
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    let qcrypto =
        quinn::crypto::rustls::QuicClientConfig::try_from(client_tls(pin.clone())).unwrap();
    endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(qcrypto)));
    let conn = endpoint
        .connect(quic_addr, "localhost")
        .unwrap()
        .await
        .unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let req = encode_frame(&ClientMessage::Reflect).unwrap();
    send.write_all(&req).await.unwrap();
    send.flush().await.unwrap();
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf).await.unwrap();
    let len = u32::from_be_bytes(len_buf) as usize;
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload).await.unwrap();
    let reply: ServerMessage = decode_frame(&payload).unwrap();
    assert!(matches!(reply, ServerMessage::Reflected { .. }));

    // TLS/TCP announce + discover + mailbox roundtrip.
    let secret = TransportSecret::from_bytes([42u8; 32]);
    let topic = secret.current_topic(1_700_000_000).unwrap();

    let mut s = connect_tcp(tcp_addr, pin.clone()).await;
    let ServerMessage::Challenge { challenge } = send_recv(
        &mut s,
        &ClientMessage::GetChallenge {
            action: PowAction::Announce,
            epoch_bucket: 100,
        },
    )
    .await
    else {
        panic!("expected challenge");
    };
    let pow = challenge.solve(100_000).unwrap();

    let mut s = connect_tcp(tcp_addr, pin.clone()).await;
    let announced = send_recv(
        &mut s,
        &ClientMessage::Announce {
            topic,
            peer_id: "peer-a".into(),
            lan_addrs: vec![],
            pow,
        },
    )
    .await;
    assert!(matches!(announced, ServerMessage::Announced { .. }));

    let mut s = connect_tcp(tcp_addr, pin.clone()).await;
    let ServerMessage::Peers { peers } = send_recv(
        &mut s,
        &ClientMessage::Discover {
            topics: vec![topic],
        },
    )
    .await
    else {
        panic!("expected peers");
    };
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].peer_id, "peer-a");

    // Mailbox put + list + get.
    let blob = b"encrypted-batch-bytes";
    let hash = hex::encode(Sha256::digest(blob));
    let mut s = connect_tcp(tcp_addr, pin.clone()).await;
    let ServerMessage::Challenge { challenge } = send_recv(
        &mut s,
        &ClientMessage::GetChallenge {
            action: PowAction::MailboxPut,
            epoch_bucket: 100,
        },
    )
    .await
    else {
        panic!("expected challenge");
    };
    let put_pow = challenge.solve(100_000).unwrap();

    let mut s = connect_tcp(tcp_addr, pin.clone()).await;
    let put_reply = send_recv(
        &mut s,
        &ClientMessage::MailboxPut {
            topic,
            hash: hash.clone(),
            body_b64: Base64::encode_string(blob),
            pow: put_pow,
        },
    )
    .await;
    assert!(matches!(put_reply, ServerMessage::Ok));

    let mut s = connect_tcp(tcp_addr, pin.clone()).await;
    let ServerMessage::MailboxData { body_b64, .. } =
        send_recv(&mut s, &ClientMessage::MailboxGet { topic, hash }).await
    else {
        panic!("expected mailbox data");
    };
    assert_eq!(Base64::decode_vec(&body_b64).unwrap(), blob);

    // Wrong SPKI pin is rejected.
    let wrong_pin = format!("spki-sha256:{}", "00".repeat(32));
    let tcp = TcpStream::connect(tcp_addr).await.unwrap();
    let connector = TlsConnector::from(client_tls(Some(wrong_pin)));
    assert!(
        connector
            .connect(ServerName::try_from("127.0.0.1".to_owned()).unwrap(), tcp)
            .await
            .is_err()
    );

    server.shutdown();
}

#[tokio::test]
async fn pairing_slot_and_blind_relay_bridge() {
    let dir = tempfile::tempdir().unwrap();
    let server = start_server(test_config(dir.path().to_path_buf()))
        .await
        .unwrap();
    let pin = server.spki_pin.clone();
    let tcp_addr = server.tcp_addr.unwrap();

    // Owner gets PoW and creates a single-use pairing slot.
    let mut s = connect_tcp(tcp_addr, pin.clone()).await;
    let ServerMessage::Challenge { challenge } = send_recv(
        &mut s,
        &ClientMessage::GetChallenge {
            action: PowAction::PairCreate,
            epoch_bucket: 100,
        },
    )
    .await
    else {
        panic!("expected challenge");
    };
    let pow = challenge.solve(100_000).unwrap();

    let channel_id = "0123456789abcdef0123456789abcdef".to_owned();
    let code = "ABC-DEF-GHJ";

    let mut owner_stream = connect_tcp(tcp_addr, pin.clone()).await;
    let frame = encode_frame(&ClientMessage::PairCreate {
        channel_id: channel_id.clone(),
        ttl_secs: 60,
        max_joins: 1,
        owner_token: None,
        pow,
    })
    .unwrap();
    owner_stream.write_all(&frame).await.unwrap();
    owner_stream.flush().await.unwrap();

    tokio::time::sleep(Duration::from_millis(50)).await;

    let mut joiner_stream = connect_tcp(tcp_addr, pin.clone()).await;
    let jframe = encode_frame(&ClientMessage::PairJoin {
        channel_id: channel_id.clone(),
    })
    .unwrap();
    joiner_stream.write_all(&jframe).await.unwrap();
    joiner_stream.flush().await.unwrap();

    // Both receive Ready.
    let mut l = [0u8; 4];
    owner_stream.read_exact(&mut l).await.unwrap();
    let mut b = vec![0u8; u32::from_be_bytes(l) as usize];
    owner_stream.read_exact(&mut b).await.unwrap();
    assert!(matches!(
        decode_frame::<ServerMessage>(&b).unwrap(),
        ServerMessage::Ready
    ));

    joiner_stream.read_exact(&mut l).await.unwrap();
    let mut b = vec![0u8; u32::from_be_bytes(l) as usize];
    joiner_stream.read_exact(&mut b).await.unwrap();
    assert!(matches!(
        decode_frame::<ServerMessage>(&b).unwrap(),
        ServerMessage::Ready
    ));

    // Exchange SPAKE2 messages through the bridged pairing slot.
    let (owner_pake, owner_msg) = PakeSession::start(PakeRole::Owner, code, &channel_id).unwrap();
    let (joiner_pake, joiner_msg) =
        PakeSession::start(PakeRole::Joiner, code, &channel_id).unwrap();

    owner_stream
        .write_all(&encode_frame(&owner_msg).unwrap())
        .await
        .unwrap();
    joiner_stream
        .write_all(&encode_frame(&joiner_msg).unwrap())
        .await
        .unwrap();
    owner_stream.flush().await.unwrap();
    joiner_stream.flush().await.unwrap();

    owner_stream.read_exact(&mut l).await.unwrap();
    let mut b = vec![0u8; u32::from_be_bytes(l) as usize];
    owner_stream.read_exact(&mut b).await.unwrap();
    let got_joiner: PakeStart = decode_frame(&b).unwrap();

    joiner_stream.read_exact(&mut l).await.unwrap();
    let mut b = vec![0u8; u32::from_be_bytes(l) as usize];
    joiner_stream.read_exact(&mut b).await.unwrap();
    let got_owner: PakeStart = decode_frame(&b).unwrap();

    let o_shared = owner_pake.finish(&got_joiner, &channel_id).unwrap();
    let j_shared = joiner_pake.finish(&got_owner, &channel_id).unwrap();
    assert_eq!(o_shared.key(), j_shared.key());
    assert_eq!(o_shared.sas(), j_shared.sas());

    server.shutdown();
}
