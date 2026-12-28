//! CLI entry point for the standalone `recursh-relay` server.

use anyhow::Result;
use clap::Parser;
use recursh_relay::{Config, server::start_server};
use std::{net::SocketAddr, path::PathBuf, time::Duration};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "recursh-relay",
    about = "Zero-knowledge discovery and relay server for Recursh"
)]
struct Args {
    /// Primary QUIC/UDP listen address.
    #[arg(long, default_value = "0.0.0.0:4433")]
    listen: SocketAddr,
    /// Optional TLS/TCP fallback listen address (omit with --no-tcp).
    #[arg(long, default_value = "0.0.0.0:4434")]
    tcp_listen: SocketAddr,
    /// Disable the TLS/TCP fallback listener.
    #[arg(long)]
    no_tcp: bool,
    /// Optional PEM certificate chain path. Auto-generates self-signed Ed25519 if omitted.
    #[arg(long)]
    tls_cert: Option<PathBuf>,
    /// Optional PEM private key path.
    #[arg(long)]
    tls_key: Option<PathBuf>,
    /// Optional directory enabling opt-in bounded dead-drop mailbox mode.
    #[arg(long)]
    mailbox_dir: Option<PathBuf>,
    /// Global mailbox disk cap in MiB.
    #[arg(long, default_value_t = 512)]
    mailbox_max_mib: u64,
    /// Per-topic mailbox cap in MiB.
    #[arg(long, default_value_t = 32)]
    mailbox_topic_mib: u64,
    /// Mailbox object retention TTL in days.
    #[arg(long, default_value_t = 14)]
    mailbox_ttl_days: u64,
    /// Minimum proof-of-work difficulty in leading zero bits.
    #[arg(long, default_value_t = 10)]
    pow_min_bits: u8,
    /// Maximum adaptive proof-of-work difficulty in leading zero bits.
    #[arg(long, default_value_t = 20)]
    pow_max_bits: u8,
    /// Per-IP requests allowed per minute.
    #[arg(long, default_value_t = 120)]
    rate_limit_per_min: u32,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let config = Config {
        quic_listen: args.listen,
        tcp_listen: (!args.no_tcp).then_some(args.tcp_listen),
        tls_cert: args.tls_cert,
        tls_key: args.tls_key,
        mailbox_dir: args.mailbox_dir,
        mailbox_max_bytes: args.mailbox_max_mib.saturating_mul(1024 * 1024),
        mailbox_topic_bytes: args.mailbox_topic_mib.saturating_mul(1024 * 1024),
        mailbox_ttl: Duration::from_secs(args.mailbox_ttl_days.saturating_mul(86_400)),
        pow_min_bits: args.pow_min_bits,
        pow_max_bits: args.pow_max_bits,
        rate_limit_per_min: args.rate_limit_per_min,
        ..Config::default()
    };

    let running = start_server(config).await?;
    if let Some(pin) = &running.spki_pin {
        tracing::info!(spki_pin = %pin, "server certificate pin");
    }

    tokio::signal::ctrl_c().await?;
    tracing::info!("shutting down recursh-relay");
    running.shutdown();
    Ok(())
}
