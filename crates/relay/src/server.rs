//! Async QUIC and TLS/TCP server implementation for `recursh-relay`.

use crate::{
    Config, Error, Metrics, Result, build_rustls_server_config, load_or_generate_tls,
    state::{LiveRegistry, MailboxStore, RateLimiter, issue_challenge, now_unix_secs, verify_pow},
};
use base64ct::{Base64, Encoding};
use recursh_relay_proto::{
    ClientMessage, MAX_OBJECT_BYTES, PowAction, ServerMessage, TopicId,
    wire::{decode_frame_with_limit, encode_frame_with_limit},
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex, atomic::Ordering},
    time::Instant,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};
use tokio_rustls::TlsAcceptor;

// Maximum encoded JSON frame including base64 expansion for MAX_OBJECT_BYTES.
const MAX_WIRE_BYTES: usize = (MAX_OBJECT_BYTES * 4) / 3 + 64 * 1024;

type BoxedStream = Box<dyn AsyncStream + Send + Unpin>;

trait AsyncStream: AsyncRead + AsyncWrite {}
impl<T: AsyncRead + AsyncWrite + ?Sized> AsyncStream for T {}

struct RendezvousEntry {
    stream: BoxedStream,
    notify: oneshot::Sender<()>,
}

/// Shared runtime state across QUIC and TLS/TCP connections.
pub struct ServerState {
    /// Server configuration.
    pub config: Config,
    /// Aggregate-only metrics.
    pub metrics: Metrics,
    rate_limiter: Mutex<RateLimiter>,
    registry: Mutex<LiveRegistry>,
    mailbox: Option<Mutex<MailboxStore>>,
    relays: Mutex<HashMap<String, RendezvousEntry>>,
    pair_waiters: Mutex<HashMap<String, RendezvousEntry>>,
    signal_queues: Mutex<HashMap<(TopicId, String), Vec<String>>>,
}

impl ServerState {
    /// Build shared state from `config`, opening the mailbox directory when configured.
    pub fn new(config: Config) -> Result<Arc<Self>> {
        let mailbox = match &config.mailbox_dir {
            Some(dir) => Some(Mutex::new(MailboxStore::open_disk(
                dir.clone(),
                config.mailbox_max_bytes,
                config.mailbox_topic_bytes,
                config.mailbox_ttl,
            )?)),
            None => None,
        };
        Ok(Arc::new(Self {
            rate_limiter: Mutex::new(RateLimiter::new(config.rate_limit_per_min)),
            registry: Mutex::new(LiveRegistry::new(
                config.announce_ttl,
                config.max_peers_per_topic,
            )),
            mailbox,
            relays: Mutex::new(HashMap::new()),
            pair_waiters: Mutex::new(HashMap::new()),
            signal_queues: Mutex::new(HashMap::new()),
            metrics: Metrics::default(),
            config,
        }))
    }

    fn load_ratio(&self) -> f64 {
        let mailbox_ratio = self
            .mailbox
            .as_ref()
            .and_then(|m| m.lock().ok())
            .map_or(0.0, |m| m.load_ratio());
        let active = self.metrics.active_connections.load(Ordering::Relaxed);
        #[allow(clippy::cast_precision_loss)]
        let conn_ratio = (active as f64 / 1000.0).clamp(0.0, 1.0);
        mailbox_ratio.max(conn_ratio)
    }

    fn mailbox_bytes(&self) -> u64 {
        self.mailbox
            .as_ref()
            .and_then(|m| m.lock().ok())
            .map_or(0, |m| m.total_bytes())
    }
}

/// Combined QUIC + optional TLS/TCP listener handles.
pub struct RunningServer {
    /// Bound QUIC UDP address.
    pub quic_addr: SocketAddr,
    /// Bound TLS/TCP fallback address, if enabled.
    pub tcp_addr: Option<SocketAddr>,
    /// SPKI SHA-256 certificate pin (`spki-sha256:<hex>`).
    pub spki_pin: Option<String>,
    /// Shared metrics and state.
    pub state: Arc<ServerState>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl RunningServer {
    /// Abort background listener tasks (used on shutdown and in tests).
    pub fn shutdown(self) {
        for task in self.tasks {
            task.abort();
        }
    }
}

/// Bind and start the QUIC listener and optional TLS/TCP fallback listener.
pub async fn start_server(config: Config) -> Result<RunningServer> {
    let tls = load_or_generate_tls(&config)?;
    let spki_pin = tls.spki_pin.clone();
    let rustls_config = build_rustls_server_config(&tls)?;
    let state = ServerState::new(config.clone())?;

    let quic_crypto = quinn::crypto::rustls::QuicServerConfig::try_from(rustls_config.clone())
        .map_err(|e| Error::Tls(e.to_string()))?;
    let quic_server_config = quinn::ServerConfig::with_crypto(Arc::new(quic_crypto));
    let endpoint = quinn::Endpoint::server(quic_server_config, config.quic_listen)?;
    let quic_addr = endpoint.local_addr()?;

    let mut tasks = Vec::new();
    let q_state = Arc::clone(&state);
    tasks.push(tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let s = Arc::clone(&q_state);
            tokio::spawn(async move {
                if let Ok(conn) = incoming.await {
                    let remote = conn.remote_address();
                    while let Ok((send, recv)) = conn.accept_bi().await {
                        let st = Arc::clone(&s);
                        let stream: BoxedStream = Box::new(BiStream { recv, send });
                        tokio::spawn(async move {
                            handle_stream(st, remote, stream).await;
                        });
                    }
                }
            });
        }
    }));

    let mut tcp_addr = None;
    if let Some(addr) = config.tcp_listen {
        let listener = TcpListener::bind(addr).await?;
        tcp_addr = Some(listener.local_addr()?);
        let acceptor = TlsAcceptor::from(rustls_config);
        let t_state = Arc::clone(&state);
        tasks.push(tokio::spawn(async move {
            while let Ok((tcp, remote)) = listener.accept().await {
                let acc = acceptor.clone();
                let st = Arc::clone(&t_state);
                tokio::spawn(async move {
                    if let Ok(tls_stream) = acc.accept(tcp).await {
                        let stream: BoxedStream = Box::new(tls_stream);
                        handle_stream(st, remote, stream).await;
                    }
                });
            }
        }));
    }

    tracing::info!(
        quic = %quic_addr,
        tcp = ?tcp_addr,
        pin = ?spki_pin,
        mailbox_enabled = config.mailbox_dir.is_some(),
        "recursh-relay started"
    );

    Ok(RunningServer {
        quic_addr,
        tcp_addr,
        spki_pin,
        state,
        tasks,
    })
}

/// Wrapper combining `quinn::RecvStream` and `quinn::SendStream` into `AsyncRead + AsyncWrite`.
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

async fn read_client_message(stream: &mut BoxedStream) -> Option<ClientMessage> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).await.ok()?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_WIRE_BYTES {
        return None;
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await.ok()?;
    decode_frame_with_limit(&payload, MAX_WIRE_BYTES).ok()
}

async fn write_server_message(
    stream: &mut BoxedStream,
    msg: &ServerMessage,
) -> std::io::Result<()> {
    let framed = encode_frame_with_limit(msg, MAX_WIRE_BYTES)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    stream.write_all(&framed).await?;
    stream.flush().await
}

#[allow(clippy::too_many_lines)]
async fn handle_stream(state: Arc<ServerState>, remote: SocketAddr, mut stream: BoxedStream) {
    state
        .metrics
        .active_connections
        .fetch_add(1, Ordering::Relaxed);
    let _guard = ActiveGuard(&state.metrics);

    let allowed = state.rate_limiter.lock().is_ok_and(|mut rl| {
        let now = Instant::now();
        rl.prune(now);
        rl.allow(remote.ip(), now)
    });
    if !allowed {
        state
            .metrics
            .rate_limit_rejections
            .fetch_add(1, Ordering::Relaxed);
        let _ = write_server_message(
            &mut stream,
            &ServerMessage::Error {
                message: "rate limit exceeded".into(),
            },
        )
        .await;
        return;
    }

    let timeout = state.config.idle_timeout;
    let Ok(Some(msg)) = tokio::time::timeout(timeout, read_client_message(&mut stream)).await
    else {
        return;
    };

    let now_secs = now_unix_secs();
    match msg {
        ClientMessage::Reflect => {
            let _ = write_server_message(
                &mut stream,
                &ServerMessage::Reflected {
                    addr: remote.to_string(),
                },
            )
            .await;
        }
        ClientMessage::GetChallenge {
            action,
            epoch_bucket,
        } => {
            let reply = match issue_challenge(
                &state.config,
                action,
                epoch_bucket,
                state.load_ratio(),
                now_secs,
            ) {
                Ok(challenge) => ServerMessage::Challenge { challenge },
                Err(e) => ServerMessage::Error {
                    message: e.to_string(),
                },
            };
            let _ = write_server_message(&mut stream, &reply).await;
        }
        ClientMessage::Announce {
            topic,
            peer_id,
            lan_addrs,
            pow,
        } => {
            if verify_pow(&state.config, &pow, PowAction::Announce, now_secs).is_err() {
                state.metrics.pow_rejections.fetch_add(1, Ordering::Relaxed);
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "invalid proof of work".into(),
                    },
                )
                .await;
                return;
            }
            let reply = state.registry.lock().map_or_else(
                |_| ServerMessage::Error {
                    message: "internal state error".into(),
                },
                |mut reg| {
                    let expires_at =
                        reg.announce(topic, peer_id, remote.to_string(), lan_addrs, now_secs);
                    ServerMessage::Announced { expires_at }
                },
            );
            let _ = write_server_message(&mut stream, &reply).await;
        }
        ClientMessage::Discover { topics } => {
            let bounded: Vec<TopicId> = topics.into_iter().take(4).collect();
            let reply = state.registry.lock().map_or_else(
                |_| ServerMessage::Error {
                    message: "internal state error".into(),
                },
                |mut reg| ServerMessage::Peers {
                    peers: reg.discover(&bounded, now_secs),
                },
            );
            let _ = write_server_message(&mut stream, &reply).await;
        }
        ClientMessage::Signal {
            topic,
            target_peer_id,
            payload,
        } => {
            if let Ok(mut queues) = state.signal_queues.lock() {
                let q = queues.entry((topic, target_peer_id)).or_default();
                if q.len() < 16 {
                    q.push(payload);
                }
            }
            let _ = write_server_message(&mut stream, &ServerMessage::Ok).await;
        }
        ClientMessage::RelayOpen { relay_id } => {
            let (tx, rx) = oneshot::channel();
            if let Ok(mut map) = state.relays.lock() {
                map.insert(relay_id.clone(), RendezvousEntry { stream, notify: tx });
            }
            let _ = tokio::time::timeout(timeout, rx).await;
            if let Ok(mut map) = state.relays.lock() {
                map.remove(&relay_id);
            }
        }
        ClientMessage::RelayJoin { relay_id } => {
            let entry = state
                .relays
                .lock()
                .ok()
                .and_then(|mut map| map.remove(&relay_id));
            let Some(mut peer) = entry else {
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "relay session not found".into(),
                    },
                )
                .await;
                return;
            };
            let _ = write_server_message(&mut peer.stream, &ServerMessage::Ready).await;
            let _ = write_server_message(&mut stream, &ServerMessage::Ready).await;
            let _ = peer.notify.send(());
            bridge_streams(&state, peer.stream, stream).await;
        }
        ClientMessage::PairCreate {
            channel_id,
            ttl_secs,
            max_joins,
            owner_token,
            pow,
        } => {
            if verify_pow(&state.config, &pow, PowAction::PairCreate, now_secs).is_err() {
                state.metrics.pow_rejections.fetch_add(1, Ordering::Relaxed);
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "invalid proof of work".into(),
                    },
                )
                .await;
                return;
            }
            let created = state.registry.lock().is_ok_and(|mut reg| {
                reg.create_pairing_slot(
                    channel_id.clone(),
                    ttl_secs,
                    max_joins,
                    owner_token,
                    now_secs,
                )
            });
            if !created {
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "pairing slot unavailable".into(),
                    },
                )
                .await;
                return;
            }
            let (tx, rx) = oneshot::channel();
            if let Ok(mut map) = state.pair_waiters.lock() {
                map.insert(channel_id.clone(), RendezvousEntry { stream, notify: tx });
            }
            let wait = std::time::Duration::from_secs(ttl_secs.clamp(30, 300));
            let timed_out = tokio::time::timeout(wait, rx).await.is_err();
            if let Ok(mut map) = state.pair_waiters.lock() {
                map.remove(&channel_id);
            }
            if timed_out && let Ok(mut reg) = state.registry.lock() {
                reg.remove_pairing_slot(&channel_id);
            }
        }
        ClientMessage::PairAccept {
            channel_id,
            owner_token,
        } => {
            let ok = state
                .registry
                .lock()
                .is_ok_and(|reg| reg.can_accept_more(&channel_id, &owner_token, now_secs));
            if !ok {
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "pairing slot closed or unauthorized".into(),
                    },
                )
                .await;
                return;
            }
            let (tx, rx) = oneshot::channel();
            if let Ok(mut map) = state.pair_waiters.lock() {
                map.insert(channel_id.clone(), RendezvousEntry { stream, notify: tx });
            }
            let _ = tokio::time::timeout(timeout, rx).await;
            if let Ok(mut map) = state.pair_waiters.lock() {
                map.remove(&channel_id);
            }
            if let Ok(mut reg) = state.registry.lock()
                && reg.remaining_joins(&channel_id) == 0
            {
                reg.remove_pairing_slot(&channel_id);
            }
        }
        ClientMessage::PairJoin { channel_id } => {
            let has_waiter = state
                .pair_waiters
                .lock()
                .is_ok_and(|map| map.contains_key(&channel_id));
            let claimed = has_waiter
                && state
                    .registry
                    .lock()
                    .is_ok_and(|mut reg| reg.claim_pairing_slot(&channel_id, now_secs));
            let entry = if claimed {
                state
                    .pair_waiters
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(&channel_id))
            } else {
                None
            };
            let Some(mut owner) = entry else {
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "pairing slot not found or already used".into(),
                    },
                )
                .await;
                return;
            };
            let _ = write_server_message(&mut owner.stream, &ServerMessage::Ready).await;
            let _ = write_server_message(&mut stream, &ServerMessage::Ready).await;
            let _ = owner.notify.send(());
            bridge_streams(&state, owner.stream, stream).await;
            if let Ok(mut reg) = state.registry.lock()
                && reg.remaining_joins(&channel_id) == 0
            {
                reg.remove_pairing_slot(&channel_id);
            }
        }
        ClientMessage::MailboxPut {
            topic,
            hash,
            body_b64,
            pow,
        } => {
            let Some(mailbox) = &state.mailbox else {
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "mailbox mode is disabled on this server".into(),
                    },
                )
                .await;
                return;
            };
            if verify_pow(&state.config, &pow, PowAction::MailboxPut, now_secs).is_err() {
                state.metrics.pow_rejections.fetch_add(1, Ordering::Relaxed);
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "invalid proof of work".into(),
                    },
                )
                .await;
                return;
            }
            let Ok(body) = Base64::decode_vec(&body_b64) else {
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "invalid base64 payload".into(),
                    },
                )
                .await;
                return;
            };
            let reply = mailbox.lock().map_or_else(
                |_| ServerMessage::Error {
                    message: "internal mailbox error".into(),
                },
                |mut store| match store.put(topic, &hash, &body, now_secs) {
                    Ok(evicted) => {
                        state
                            .metrics
                            .mailbox_evictions
                            .fetch_add(evicted, Ordering::Relaxed);
                        ServerMessage::Ok
                    }
                    Err(msg) => ServerMessage::Error {
                        message: msg.into(),
                    },
                },
            );
            let _ = write_server_message(&mut stream, &reply).await;
        }
        ClientMessage::MailboxList { topics } => {
            let Some(mailbox) = &state.mailbox else {
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "mailbox mode is disabled on this server".into(),
                    },
                )
                .await;
                return;
            };
            let bounded: Vec<TopicId> = topics.into_iter().take(4).collect();
            let reply = mailbox.lock().map_or_else(
                |_| ServerMessage::Error {
                    message: "internal mailbox error".into(),
                },
                |mut store| ServerMessage::MailboxObjects {
                    objects: store.list(&bounded, now_secs),
                },
            );
            let _ = write_server_message(&mut stream, &reply).await;
        }
        ClientMessage::MailboxGet { topic, hash } => {
            let Some(mailbox) = &state.mailbox else {
                let _ = write_server_message(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "mailbox mode is disabled on this server".into(),
                    },
                )
                .await;
                return;
            };
            let reply = mailbox.lock().map_or_else(
                |_| ServerMessage::Error {
                    message: "internal mailbox error".into(),
                },
                |mut store| {
                    store.get(topic, &hash, now_secs).map_or_else(
                        || ServerMessage::Error {
                            message: "object not found".into(),
                        },
                        |bytes| ServerMessage::MailboxData {
                            topic,
                            hash,
                            body_b64: Base64::encode_string(&bytes),
                        },
                    )
                },
            );
            let _ = write_server_message(&mut stream, &reply).await;
        }
    }
    let _ = state.mailbox_bytes();
}

struct LimitedStream {
    inner: BoxedStream,
    remaining_read: u64,
}

impl AsyncRead for LimitedStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.remaining_read == 0 {
            return std::task::Poll::Ready(Ok(()));
        }
        let before = buf.filled().len();
        let poll = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(poll, std::task::Poll::Ready(Ok(()))) {
            let read = (buf.filled().len() - before) as u64;
            self.remaining_read = self.remaining_read.saturating_sub(read);
        }
        poll
    }
}

impl AsyncWrite for LimitedStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

async fn bridge_streams(state: &ServerState, a: BoxedStream, b: BoxedStream) {
    let limit = state.config.relay_byte_limit;
    let idle = state.config.idle_timeout;
    let mut a_limited = LimitedStream {
        inner: a,
        remaining_read: limit,
    };
    let mut b_limited = LimitedStream {
        inner: b,
        remaining_read: limit,
    };
    let result = tokio::time::timeout(
        idle,
        tokio::io::copy_bidirectional(&mut a_limited, &mut b_limited),
    )
    .await;
    if let Ok(Ok((to_b, to_a))) = result {
        state
            .metrics
            .bytes_relayed
            .fetch_add(to_a.saturating_add(to_b), Ordering::Relaxed);
    }
}

struct ActiveGuard<'a>(&'a Metrics);
impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.active_connections.fetch_sub(1, Ordering::Relaxed);
    }
}
