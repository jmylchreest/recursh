//! Optional feature-gated relay client for discovery, PAKE pairing, blind
//! relaying, and bounded mailbox catch-up.

#![allow(clippy::missing_errors_doc, deprecated)]

use crate::{Error, Key, Result, Store, open, random, seal};
use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Payload},
};
use base64ct::{Base64, Encoding};
use recursh_relay_proto::{
    ClientMessage, MAX_OBJECT_BYTES, PairingTicket, PakeRole, PakeSession, PakeStart,
    PeerCandidate, PowAction, RelayEndpoint, ServerMessage, SignedRelayList, TopicId,
    TransportSecret,
    tls::cert_spki_pin,
    wire::{MailboxEntry, decode_frame_with_limit, encode_frame_with_limit},
};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::TlsConnector;

const MAX_WIRE_BYTES: usize = (MAX_OBJECT_BYTES * 4) / 3 + 64 * 1024;
const TRANSPORT_AAD: &[u8] = b"recursh-transport-v1";
const TRANSPORT_FILE: &str = "transport";
const MAX_POW_ATTEMPTS: u64 = 10_000_000;

/// Locally persisted group transport state (stored encrypted in private state).
#[derive(Clone, Serialize, Deserialize)]
pub struct TransportState {
    /// Hex-encoded 256-bit group `TransportSecret`.
    pub transport_secret_hex: String,
    /// Active monotonic transport epoch.
    pub transport_epoch: u64,
    /// Owner-signed list of relay endpoints.
    pub relay_list: Option<SignedRelayList>,
}

impl TransportState {
    /// Create a fresh transport state with a random secret.
    pub fn fresh(epoch: u64) -> Result<Self> {
        let secret = TransportSecret::generate().map_err(|_| Error::Random)?;
        Ok(Self {
            transport_secret_hex: secret.to_hex(),
            transport_epoch: epoch,
            relay_list: None,
        })
    }

    /// Decode the held [`TransportSecret`].
    pub fn secret(&self) -> Result<TransportSecret> {
        TransportSecret::from_hex(&self.transport_secret_hex).map_err(|_| Error::Invalid)
    }

    /// Persist encrypted in private state directory.
    pub fn save(&self, store: &Store, key: &Key) -> Result<()> {
        let raw = serde_json::to_vec(self).map_err(|_| Error::Invalid)?;
        store.replace(TRANSPORT_FILE, &seal(key, TRANSPORT_AAD, &raw)?)
    }

    /// Load encrypted transport state from private state directory.
    pub fn load(store: &Store, key: &Key) -> Result<Option<Self>> {
        let path = store.0.join(TRANSPORT_FILE);
        if !path.exists() {
            return Ok(None);
        }
        let bytes = std::fs::read(path)?;
        let raw = open(key, TRANSPORT_AAD, &bytes)?;
        let state: Self = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
        Ok(Some(state))
    }
}

/// Encrypted pairing payload exchanged inside the PAKE-derived session key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingPayload {
    /// Sender's serialized public device record (JSON).
    pub public_json: String,
    /// Group transport secret (sent by owner only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport_secret_hex: Option<String>,
    /// Owner-signed relay list (sent by owner only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_list: Option<SignedRelayList>,
    /// Owner-signed exchange roster JSON (sent by owner when auto-approving).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_roster_json: Option<String>,
}

/// Unified async stream over QUIC or TLS/TCP.
pub trait RelayStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + ?Sized> RelayStream for T {}

/// Boxed bidirectional stream returned by relay and pairing sessions.
pub type BoxedRelayStream = Box<dyn RelayStream>;

struct BiStream {
    recv: quinn::RecvStream,
    send: quinn::SendStream,
}

impl AsyncRead for BiStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.recv).poll_read(cx, buf)
    }
}

impl AsyncWrite for BiStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match std::pin::Pin::new(&mut self.send).poll_write(cx, buf) {
            std::task::Poll::Ready(Ok(n)) => std::task::Poll::Ready(Ok(n)),
            std::task::Poll::Ready(Err(e)) => std::task::Poll::Ready(Err(e.into())),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.send).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.send).poll_shutdown(cx)
    }
}

/// Client for communicating with a single `recursh-relay` endpoint.
pub struct RelayClient {
    endpoint: RelayEndpoint,
    timeout: Duration,
}

impl RelayClient {
    /// Create a client targeting `endpoint`.
    #[must_use]
    pub const fn new(endpoint: RelayEndpoint) -> Self {
        Self {
            endpoint,
            timeout: Duration::from_secs(10),
        }
    }

    /// Query the caller's observed external address (STUN-style reflection).
    pub async fn reflect(&self) -> Result<String> {
        match self.request(&ClientMessage::Reflect).await? {
            ServerMessage::Reflected { addr } => Ok(addr),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Request a `PoW` challenge, solve it, and announce presence in `topic`.
    pub async fn announce(
        &self,
        topic: TopicId,
        peer_id: String,
        lan_addrs: Vec<String>,
    ) -> Result<u64> {
        let now = now_unix_secs();
        let epoch_bucket = TransportSecret::epoch_bucket(now);
        let pow = self
            .solve_challenge(PowAction::Announce, epoch_bucket)
            .await?;
        match self
            .request(&ClientMessage::Announce {
                topic,
                peer_id,
                lan_addrs,
                pow,
            })
            .await?
        {
            ServerMessage::Announced { expires_at } => Ok(expires_at),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Discover online peers across `topics`.
    pub async fn discover(&self, topics: Vec<TopicId>) -> Result<Vec<PeerCandidate>> {
        match self.request(&ClientMessage::Discover { topics }).await? {
            ServerMessage::Peers { peers } => Ok(peers),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Upload an immutable encrypted object to the server's opt-in mailbox.
    pub async fn mailbox_put(&self, topic: TopicId, body: &[u8]) -> Result<String> {
        let hash = hex::encode(Sha256::digest(body));
        let now = now_unix_secs();
        let epoch_bucket = TransportSecret::epoch_bucket(now);
        let pow = self
            .solve_challenge(PowAction::MailboxPut, epoch_bucket)
            .await?;
        match self
            .request(&ClientMessage::MailboxPut {
                topic,
                hash: hash.clone(),
                body_b64: Base64::encode_string(body),
                pow,
            })
            .await?
        {
            ServerMessage::Ok => Ok(hash),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// List objects currently retained in the mailbox for `topics`.
    pub async fn mailbox_list(&self, topics: Vec<TopicId>) -> Result<Vec<MailboxEntry>> {
        match self.request(&ClientMessage::MailboxList { topics }).await? {
            ServerMessage::MailboxObjects { objects } => Ok(objects),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Fetch and SHA-256 verify an object from the mailbox.
    pub async fn mailbox_get(&self, topic: TopicId, hash: &str) -> Result<Vec<u8>> {
        match self
            .request(&ClientMessage::MailboxGet {
                topic,
                hash: hash.to_owned(),
            })
            .await?
        {
            ServerMessage::MailboxData { body_b64, .. } => {
                let bytes = Base64::decode_vec(&body_b64).map_err(|_| Error::Invalid)?;
                let actual = hex::encode(Sha256::digest(&bytes));
                if actual != hash.to_ascii_lowercase() {
                    return Err(Error::Exchange("mailbox returned unauthenticated object"));
                }
                Ok(bytes)
            }
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Open a single-use or bounded multi-join pairing slot and return the
    /// bridged stream once the first joiner arrives.
    pub async fn open_pair_channel(
        &self,
        channel_id: String,
        ttl_secs: u64,
    ) -> Result<BoxedRelayStream> {
        self.open_multi_pair_channel(channel_id, ttl_secs, 1, None)
            .await
    }

    /// Open a pairing slot allowing up to `max_joins` independent handshakes.
    pub async fn open_multi_pair_channel(
        &self,
        channel_id: String,
        ttl_secs: u64,
        max_joins: u32,
        owner_token: Option<String>,
    ) -> Result<BoxedRelayStream> {
        let now = now_unix_secs();
        let epoch_bucket = TransportSecret::epoch_bucket(now);
        let pow = self
            .solve_challenge(PowAction::PairCreate, epoch_bucket)
            .await?;
        let mut stream = self.connect_stream().await?;
        write_client_msg(
            &mut stream,
            &ClientMessage::PairCreate {
                channel_id,
                ttl_secs,
                max_joins,
                owner_token,
                pow,
            },
        )
        .await?;
        match read_server_msg(&mut stream).await? {
            ServerMessage::Ready => Ok(stream),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Wait for the next joiner on an active multi-join pairing slot.
    pub async fn accept_next_pair_channel(
        &self,
        channel_id: String,
        owner_token: String,
    ) -> Result<BoxedRelayStream> {
        let mut stream = self.connect_stream().await?;
        write_client_msg(
            &mut stream,
            &ClientMessage::PairAccept {
                channel_id,
                owner_token,
            },
        )
        .await?;
        match read_server_msg(&mut stream).await? {
            ServerMessage::Ready => Ok(stream),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Join an existing single-use pairing slot.
    pub async fn join_pair_channel(&self, channel_id: String) -> Result<BoxedRelayStream> {
        let mut stream = self.connect_stream().await?;
        write_client_msg(&mut stream, &ClientMessage::PairJoin { channel_id }).await?;
        match read_server_msg(&mut stream).await? {
            ServerMessage::Ready => Ok(stream),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Open a blind relay stream and wait for a peer to join.
    pub async fn open_relay(&self, relay_id: String) -> Result<BoxedRelayStream> {
        let mut stream = self.connect_stream().await?;
        write_client_msg(&mut stream, &ClientMessage::RelayOpen { relay_id }).await?;
        match read_server_msg(&mut stream).await? {
            ServerMessage::Ready => Ok(stream),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    /// Join an open blind relay stream.
    pub async fn join_relay(&self, relay_id: String) -> Result<BoxedRelayStream> {
        let mut stream = self.connect_stream().await?;
        write_client_msg(&mut stream, &ClientMessage::RelayJoin { relay_id }).await?;
        match read_server_msg(&mut stream).await? {
            ServerMessage::Ready => Ok(stream),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    async fn solve_challenge(
        &self,
        action: PowAction,
        epoch_bucket: u64,
    ) -> Result<recursh_relay_proto::PowSolution> {
        match self
            .request(&ClientMessage::GetChallenge {
                action,
                epoch_bucket,
            })
            .await?
        {
            ServerMessage::Challenge { challenge } => challenge
                .solve(MAX_POW_ATTEMPTS)
                .map_err(|_| Error::Exchange("proof of work search exhausted")),
            ServerMessage::Error { message } => Err(Error::Io(std::io::Error::other(message))),
            _ => Err(Error::Invalid),
        }
    }

    async fn request(&self, msg: &ClientMessage) -> Result<ServerMessage> {
        let mut stream = self.connect_stream().await?;
        write_client_msg(&mut stream, msg).await?;
        tokio::time::timeout(self.timeout, read_server_msg(&mut stream))
            .await
            .map_err(|_| {
                Error::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "relay timeout",
                ))
            })?
    }

    /// Connect using QUIC when the scheme is `quic://`, or TLS/TCP when `tls://`.
    pub async fn connect_stream(&self) -> Result<BoxedRelayStream> {
        let tls_config = build_client_tls_config(self.endpoint.pin.clone())?;
        if let Some(host_port) = self.endpoint.url.strip_prefix("quic://") {
            let (host, addr) = resolve_host_port(host_port).await?;
            let bind: SocketAddr = if addr.is_ipv6() {
                "[::]:0".parse().map_err(|_| Error::Invalid)?
            } else {
                "0.0.0.0:0".parse().map_err(|_| Error::Invalid)?
            };
            let mut endpoint = quinn::Endpoint::client(bind)?;
            let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls_config)
                .map_err(|_| Error::Invalid)?;
            endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(quic_crypto)));
            let connecting = endpoint
                .connect(addr, &host)
                .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
            let conn = tokio::time::timeout(self.timeout, connecting)
                .await
                .map_err(|_| {
                    Error::Io(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "quic connect timeout",
                    ))
                })?
                .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
            let (send, recv) = conn
                .open_bi()
                .await
                .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
            Ok(Box::new(BiStream { recv, send }))
        } else if let Some(host_port) = self.endpoint.url.strip_prefix("tls://") {
            let (host, addr) = resolve_host_port(host_port).await?;
            let tcp = tokio::time::timeout(self.timeout, TcpStream::connect(addr))
                .await
                .map_err(|_| {
                    Error::Io(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "tcp connect timeout",
                    ))
                })??;
            let server_name = ServerName::try_from(host).map_err(|_| Error::Invalid)?;
            let connector = TlsConnector::from(tls_config);
            let stream = connector.connect(server_name, tcp).await?;
            Ok(Box::new(stream))
        } else {
            Err(Error::Exchange("unsupported relay URL scheme"))
        }
    }
}

/// Complete the owner side of a PAKE-protected pairing exchange over `stream`.
///
/// Returns `(peer_payload, sas_code)`.
pub async fn run_pairing_owner(
    stream: &mut BoxedRelayStream,
    ticket: &PairingTicket,
    owner_payload: &PairingPayload,
) -> Result<(PairingPayload, String)> {
    let (peer, sas, _key) =
        run_pairing_handshake(stream, PakeRole::Owner, ticket, owner_payload).await?;
    Ok((peer, sas))
}

/// Complete the owner side of a PAKE-protected pairing exchange and run
/// `approve_fn(peer.public_json)` to sign and transmit the updated roster over
/// the same encrypted channel.
pub async fn run_pairing_owner_with_approval<F>(
    stream: &mut BoxedRelayStream,
    ticket: &PairingTicket,
    owner_payload: &PairingPayload,
    approve_fn: F,
) -> Result<(PairingPayload, String, Option<String>)>
where
    F: FnOnce(&str) -> Result<String>,
{
    let (peer, sas, key) =
        run_pairing_handshake(stream, PakeRole::Owner, ticket, owner_payload).await?;
    let signed_roster = approve_fn(&peer.public_json)?;
    let sealed = seal_pake(&key, b"recursh-pair-roster-v1", signed_roster.as_bytes())?;
    write_raw_frame(stream, &Base64::encode_string(&sealed)).await?;
    Ok((peer, sas, Some(signed_roster)))
}

/// Complete the joiner side of a PAKE-protected pairing exchange over `stream`.
///
/// Returns `(owner_payload, sas_code)`.
pub async fn run_pairing_joiner(
    stream: &mut BoxedRelayStream,
    ticket: &PairingTicket,
    joiner_payload: &PairingPayload,
) -> Result<(PairingPayload, String)> {
    let (peer, sas, _key) =
        run_pairing_handshake(stream, PakeRole::Joiner, ticket, joiner_payload).await?;
    Ok((peer, sas))
}

/// Complete the joiner side of a PAKE-protected pairing exchange and receive
/// the owner-signed roster pushed immediately after auto-approval.
pub async fn run_pairing_joiner_with_roster(
    stream: &mut BoxedRelayStream,
    ticket: &PairingTicket,
    joiner_payload: &PairingPayload,
) -> Result<(PairingPayload, String, String)> {
    let (peer, sas, key) =
        run_pairing_handshake(stream, PakeRole::Joiner, ticket, joiner_payload).await?;
    let roster_b64: String = read_raw_frame(stream).await?;
    let roster_ct = Base64::decode_vec(&roster_b64).map_err(|_| Error::Invalid)?;
    let roster_bytes = open_pake(&key, b"recursh-pair-roster-v1", &roster_ct)?;
    let roster_json = String::from_utf8(roster_bytes).map_err(|_| Error::Invalid)?;
    Ok((peer, sas, roster_json))
}

async fn run_pairing_handshake(
    stream: &mut BoxedRelayStream,
    role: PakeRole,
    ticket: &PairingTicket,
    own_payload: &PairingPayload,
) -> Result<(PairingPayload, String, [u8; 32])> {
    let (session, start_msg) =
        PakeSession::start(role, &ticket.secret, &ticket.channel_id).map_err(|_| Error::Invalid)?;
    write_raw_frame(stream, &start_msg).await?;
    let peer_start: PakeStart = read_raw_frame(stream).await?;
    let shared = session
        .finish(&peer_start, &ticket.channel_id)
        .map_err(|_| Error::Exchange("PAKE verification failed"))?;

    let aad: &[u8] = match role {
        PakeRole::Owner => b"recursh-pair-owner-v1",
        PakeRole::Joiner => b"recursh-pair-joiner-v1",
    };
    let peer_aad: &[u8] = match role {
        PakeRole::Owner => b"recursh-pair-joiner-v1",
        PakeRole::Joiner => b"recursh-pair-owner-v1",
    };
    let own_bytes = serde_json::to_vec(own_payload).map_err(|_| Error::Invalid)?;
    let sealed_own = seal_pake(shared.key(), aad, &own_bytes)?;
    write_raw_frame(stream, &Base64::encode_string(&sealed_own)).await?;

    let peer_b64: String = read_raw_frame(stream).await?;
    let peer_ct = Base64::decode_vec(&peer_b64).map_err(|_| Error::Invalid)?;
    let peer_plain = open_pake(shared.key(), peer_aad, &peer_ct)?;
    let peer_payload: PairingPayload =
        serde_json::from_slice(&peer_plain).map_err(|_| Error::Invalid)?;

    Ok((peer_payload, shared.sas().to_owned(), *shared.key()))
}

fn seal_pake(key: &[u8; 32], aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<12>()?;
    let cipher = Aes256Gcm::new(key.into());
    let mut out = nonce.to_vec();
    out.extend(
        cipher
            .encrypt((&nonce).into(), Payload { msg: data, aad })
            .map_err(|_| Error::Invalid)?,
    );
    Ok(out)
}

fn open_pake(key: &[u8; 32], aad: &[u8], bytes: &[u8]) -> Result<Vec<u8>> {
    let (nonce_slice, ct) = bytes.split_at_checked(12).ok_or(Error::Invalid)?;
    let nonce: &[u8; 12] = nonce_slice.try_into().map_err(|_| Error::Invalid)?;
    let cipher = Aes256Gcm::new(key.into());
    cipher
        .decrypt(nonce.into(), Payload { msg: ct, aad })
        .map_err(|_| Error::Exchange("pairing decryption failed (wrong code?)"))
}

async fn resolve_host_port(host_port: &str) -> Result<(String, SocketAddr)> {
    let (host, port_str) = host_port
        .rsplit_once(':')
        .ok_or(Error::Exchange("relay url must include host:port"))?;
    let clean_host = host.trim_matches(|c| c == '[' || c == ']').to_owned();
    let _port: u16 = port_str.parse().map_err(|_| Error::Invalid)?;
    let addr = tokio::net::lookup_host(host_port)
        .await?
        .next()
        .ok_or(Error::Exchange("could not resolve relay hostname"))?;
    Ok((clean_host, addr))
}

async fn write_client_msg(stream: &mut BoxedRelayStream, msg: &ClientMessage) -> Result<()> {
    let framed = encode_frame_with_limit(msg, MAX_WIRE_BYTES).map_err(|_| Error::Invalid)?;
    stream.write_all(&framed).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_server_msg(stream: &mut BoxedRelayStream) -> Result<ServerMessage> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_WIRE_BYTES {
        return Err(Error::Invalid);
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await?;
    decode_frame_with_limit(&payload, MAX_WIRE_BYTES).map_err(|_| Error::Invalid)
}

async fn write_raw_frame<T: Serialize + Sync>(
    stream: &mut BoxedRelayStream,
    msg: &T,
) -> Result<()> {
    let framed = encode_frame_with_limit(msg, MAX_WIRE_BYTES).map_err(|_| Error::Invalid)?;
    stream.write_all(&framed).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_raw_frame<T: serde::de::DeserializeOwned>(
    stream: &mut BoxedRelayStream,
) -> Result<T> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_WIRE_BYTES {
        return Err(Error::Invalid);
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await?;
    decode_frame_with_limit(&payload, MAX_WIRE_BYTES).map_err(|_| Error::Invalid)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn build_client_tls_config(expected_pin: Option<String>) -> Result<Arc<rustls::ClientConfig>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Invalid)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinVerifier {
            expected_pin,
            crypto_provider: Arc::new(rustls::crypto::ring::default_provider()),
        }))
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"recursh-relay-v1".to_vec()];
    Ok(Arc::new(cfg))
}

#[derive(Debug)]
struct PinVerifier {
    expected_pin: Option<String>,
    crypto_provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if let Some(expected) = &self.expected_pin {
            let actual = cert_spki_pin(end_entity.as_ref())
                .ok_or_else(|| rustls::Error::General("unable to extract server SPKI".into()))?;
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(rustls::Error::General("server SPKI pin mismatch".into()));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.crypto_provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.crypto_provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.crypto_provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Opaque envelope stored inside the dead-drop mailbox so the relay never learns
/// exchange filenames, writers, or rosters.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MailboxEnvelope {
    name: String,
    body_b64: String,
}

const MAILBOX_AAD: &[u8] = b"recursh-mailbox-envelope-v1";

fn mailbox_key(secret: &TransportSecret) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"recursh-mailbox-key-v1");
    hasher.update(secret.as_bytes());
    hasher.finalize().into()
}

/// Push all local exchange files in `exchange_dir` to the relay's dead-drop
/// mailbox as AES-256-GCM encrypted envelopes keyed by `secret`.
///
/// The relay only ever observes opaque ciphertext, size, and SHA-256 hash.
pub async fn mailbox_push_dir(
    client: &RelayClient,
    secret: &TransportSecret,
    topic: TopicId,
    exchange_dir: &std::path::Path,
) -> Result<usize> {
    if !exchange_dir.exists() {
        return Ok(0);
    }
    let key = mailbox_key(secret);
    let existing_count = client.mailbox_list(vec![topic]).await?.len();
    let _ = existing_count;
    let mut uploaded = 0;
    for entry in std::fs::read_dir(exchange_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let bytes = std::fs::read(entry.path())?;
        let envelope = MailboxEnvelope {
            name,
            body_b64: Base64::encode_string(&bytes),
        };
        let plain = serde_json::to_vec(&envelope).map_err(|_| Error::Invalid)?;
        let ciphertext = seal_pake(&key, MAILBOX_AAD, &plain)?;
        client.mailbox_put(topic, &ciphertext).await?;
        uploaded += 1;
    }
    Ok(uploaded)
}

/// Pull and decrypt missing exchange files from the relay's dead-drop mailbox
/// into `exchange_dir`. Rejects tampered envelopes and unsafe filenames, and
/// never overwrites immutable files.
pub async fn mailbox_pull_dir(
    client: &RelayClient,
    secret: &TransportSecret,
    topics: Vec<TopicId>,
    exchange_dir: &std::path::Path,
) -> Result<usize> {
    std::fs::create_dir_all(exchange_dir)?;
    let key = mailbox_key(secret);
    let objects = client.mailbox_list(topics).await?;
    let mut pulled = 0;
    for obj in objects {
        let ciphertext = client.mailbox_get(obj.topic, &obj.hash).await?;
        let Ok(raw) = open_pake(&key, MAILBOX_AAD, &ciphertext) else {
            // Skip envelopes encrypted with a different epoch/secret or corrupted.
            continue;
        };
        let env: MailboxEnvelope = serde_json::from_slice(&raw).map_err(|_| Error::Invalid)?;
        if env.name.is_empty()
            || env.name.contains('/')
            || env.name.contains('\\')
            || env.name.contains("..")
        {
            return Err(Error::Exchange("unsafe filename in mailbox envelope"));
        }
        let dest = exchange_dir.join(&env.name);
        if dest.exists() {
            continue;
        }
        let bytes = Base64::decode_vec(&env.body_b64).map_err(|_| Error::Invalid)?;
        std::fs::write(&dest, bytes)?;
        pulled += 1;
    }
    Ok(pulled)
}
