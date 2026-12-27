//! Standalone zero-knowledge discovery, blind relay, and optional bounded
//! mailbox server for Recursh.

#![allow(clippy::missing_errors_doc, deprecated)]

pub mod server;
pub mod state;

use recursh_relay_proto::GeneratedCert;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::{
    fs::File,
    io::BufReader,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// Server configuration for `recursh-relay`.
#[derive(Debug, Clone)]
pub struct Config {
    /// Primary QUIC/UDP listen address.
    pub quic_listen: SocketAddr,
    /// Optional TLS/TCP fallback listen address.
    pub tcp_listen: Option<SocketAddr>,
    /// Optional PEM certificate chain path (auto-generates self-signed Ed25519 if omitted).
    pub tls_cert: Option<PathBuf>,
    /// Optional PEM private key path.
    pub tls_key: Option<PathBuf>,
    /// Optional directory enabling bounded dead-drop mailbox mode.
    pub mailbox_dir: Option<PathBuf>,
    /// Global mailbox disk budget in bytes.
    pub mailbox_max_bytes: u64,
    /// Per-topic mailbox budget in bytes.
    pub mailbox_topic_bytes: u64,
    /// Maximum object retention TTL for mailbox blobs.
    pub mailbox_ttl: Duration,
    /// Announcement TTL in live discovery mode.
    pub announce_ttl: Duration,
    /// Maximum peers retained per topic bucket.
    pub max_peers_per_topic: usize,
    /// Minimum `PoW` difficulty in leading zero bits.
    pub pow_min_bits: u8,
    /// Maximum adaptive `PoW` difficulty in leading zero bits.
    pub pow_max_bits: u8,
    /// Per-IP requests allowed per minute.
    pub rate_limit_per_min: u32,
    /// Per-session byte quota for blind relays.
    pub relay_byte_limit: u64,
    /// Idle timeout for connections and waiting rendezvous slots.
    pub idle_timeout: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            quic_listen: ([0, 0, 0, 0], 4433).into(),
            tcp_listen: Some(([0, 0, 0, 0], 4434).into()),
            tls_cert: None,
            tls_key: None,
            mailbox_dir: None,
            mailbox_max_bytes: 512 * 1024 * 1024,
            mailbox_topic_bytes: 32 * 1024 * 1024,
            mailbox_ttl: Duration::from_hours(14 * 24),
            announce_ttl: Duration::from_secs(120),
            max_peers_per_topic: 64,
            pow_min_bits: 10,
            pow_max_bits: 20,
            rate_limit_per_min: 120,
            relay_byte_limit: 64 * 1024 * 1024,
            idle_timeout: Duration::from_secs(60),
        }
    }
}

/// Aggregate-only metrics. Never records IP-to-topic or peer identity mappings.
#[derive(Debug, Default)]
pub struct Metrics {
    /// Currently active client connections.
    pub active_connections: AtomicU64,
    /// Total bytes forwarded through blind relay sessions.
    pub bytes_relayed: AtomicU64,
    /// Total proof-of-work rejections.
    pub pow_rejections: AtomicU64,
    /// Total per-IP rate-limit rejections.
    pub rate_limit_rejections: AtomicU64,
    /// Total mailbox blobs evicted under TTL or quota pressure.
    pub mailbox_evictions: AtomicU64,
}

impl Metrics {
    /// Emit a single aggregate metrics snapshot via `tracing`.
    pub fn log_snapshot(&self, mailbox_bytes: u64) {
        tracing::info!(
            active_connections = self.active_connections.load(Ordering::Relaxed),
            bytes_relayed = self.bytes_relayed.load(Ordering::Relaxed),
            mailbox_bytes,
            mailbox_evictions = self.mailbox_evictions.load(Ordering::Relaxed),
            pow_rejections = self.pow_rejections.load(Ordering::Relaxed),
            rate_limit_rejections = self.rate_limit_rejections.load(Ordering::Relaxed),
            "relay metrics snapshot"
        );
    }
}

/// Errors returned by `recursh-relay`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Protocol error.
    #[error(transparent)]
    Proto(#[from] recursh_relay_proto::Error),
    /// TLS configuration error.
    #[error("tls error: {0}")]
    Tls(String),
    /// Invalid server configuration.
    #[error("config error: {0}")]
    Config(&'static str),
}

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Loaded TLS certificate chain, private key, and optional SPKI pin.
pub struct TlsMaterial {
    /// DER certificate chain.
    pub certs: Vec<CertificateDer<'static>>,
    /// DER private key.
    pub key: PrivateKeyDer<'static>,
    /// SPKI SHA-256 pin for the leaf certificate if available.
    pub spki_pin: Option<String>,
}

/// Load PEM TLS material from disk or generate a self-signed Ed25519 certificate.
pub fn load_or_generate_tls(config: &Config) -> Result<TlsMaterial> {
    match (&config.tls_cert, &config.tls_key) {
        (Some(cert_path), Some(key_path)) => {
            let mut cert_reader = BufReader::new(File::open(cert_path)?);
            let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
                .collect::<std::result::Result<Vec<_>, _>>(
            )?;
            if certs.is_empty() {
                return Err(Error::Tls("no certificates found in PEM file".into()));
            }
            let mut key_reader = BufReader::new(File::open(key_path)?);
            let key = rustls_pemfile::private_key(&mut key_reader)?
                .ok_or_else(|| Error::Tls("no private key found in PEM file".into()))?;
            let spki_pin = recursh_relay_proto::tls::cert_spki_pin(certs[0].as_ref());
            Ok(TlsMaterial {
                certs,
                key,
                spki_pin,
            })
        }
        (None, None) => {
            let generated = GeneratedCert::generate_self_signed("recursh-relay")?;
            let cert = CertificateDer::from(generated.cert_der);
            let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(generated.key_der));
            Ok(TlsMaterial {
                certs: vec![cert],
                key,
                spki_pin: Some(generated.spki_pin),
            })
        }
        _ => Err(Error::Config(
            "both --tls-cert and --tls-key must be provided together",
        )),
    }
}

/// Build a `rustls::ServerConfig` using the ring crypto provider.
pub fn build_rustls_server_config(tls: &TlsMaterial) -> Result<Arc<rustls::ServerConfig>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut server_config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(tls.certs.clone(), tls.key.clone_key())
        .map_err(|e| Error::Tls(e.to_string()))?;
    server_config.alpn_protocols = vec![b"recursh-relay-v1".to_vec()];
    Ok(Arc::new(server_config))
}
