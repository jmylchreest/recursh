//! Short-lived pairing tickets and URI encoding.

use crate::{Error, RelayEndpoint, Result, random_bytes};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// Default pairing slot lifetime (5 minutes).
pub const PAIRING_TTL_SECS: u64 = 300;

/// Maximum number of devices allowed to redeem a single multi-join pairing ticket.
pub const MAX_PAIRING_JOINS: u32 = 16;

/// Single-use ticket shared out-of-band (URI or short code) during pairing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingTicket {
    /// Relay URL hosting the ephemeral pairing slot.
    pub server_url: String,
    /// Optional SPKI SHA-256 certificate pin (`spki-sha256:<hex>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// Opaque 128-bit channel identifier (hex-encoded, 32 chars).
    pub channel_id: String,
    /// Human-typeable short secret feeding the SPAKE2 handshake.
    pub secret: String,
}

impl Drop for PairingTicket {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

impl PairingTicket {
    /// Generate a fresh pairing ticket pointing at `server_url`.
    pub fn generate(server_url: String, pin: Option<String>) -> Result<Self> {
        let endpoint = RelayEndpoint {
            url: server_url.clone(),
            pin: pin.clone(),
        };
        endpoint.validate()?;
        let channel_id = hex::encode(random_bytes::<16>()?);
        let secret_bytes = random_bytes::<6>()?;
        let secret = format_short_secret(secret_bytes);
        Ok(Self {
            server_url,
            pin,
            channel_id,
            secret,
        })
    }

    /// Encode as a compact `recursh://pair?...` URI suitable for pasting or QR encoding.
    #[must_use]
    pub fn to_uri(&self) -> String {
        let mut uri = format!(
            "recursh://pair?s={}&c={}&k={}",
            percent_encode(&self.server_url),
            self.channel_id,
            self.secret
        );
        if let Some(pin) = &self.pin {
            uri.push_str("&p=");
            uri.push_str(&percent_encode(pin));
        }
        uri
    }

    /// Parse a `recursh://pair?...` URI.
    pub fn from_uri(uri: &str) -> Result<Self> {
        let query = uri
            .strip_prefix("recursh://pair?")
            .ok_or(Error::Pairing("uri must start with recursh://pair?"))?;
        let mut server_url = None;
        let mut channel_id = None;
        let mut secret = None;
        let mut pin = None;
        for pair in query.split('&') {
            let (k, v) = pair
                .split_once('=')
                .ok_or(Error::Pairing("malformed query parameter"))?;
            let decoded = percent_decode(v)?;
            match k {
                "s" => server_url = Some(decoded),
                "c" => channel_id = Some(decoded),
                "k" => secret = Some(decoded),
                "p" => pin = Some(decoded),
                _ => {}
            }
        }
        let ticket = Self {
            server_url: server_url.ok_or(Error::Pairing("missing server url"))?,
            pin,
            channel_id: channel_id.ok_or(Error::Pairing("missing channel id"))?,
            secret: secret.ok_or(Error::Pairing("missing pairing secret"))?,
        };
        ticket.validate()?;
        Ok(ticket)
    }

    /// Validate fields before connecting.
    pub fn validate(&self) -> Result<()> {
        RelayEndpoint {
            url: self.server_url.clone(),
            pin: self.pin.clone(),
        }
        .validate()?;
        if self.channel_id.len() != 32 || !self.channel_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Pairing("channel id must be 32 hex characters"));
        }
        if self.secret.trim().is_empty() {
            return Err(Error::Pairing("pairing secret cannot be empty"));
        }
        Ok(())
    }
}

fn format_short_secret(bytes: [u8; 6]) -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut out = String::with_capacity(11);
    let mut value: u64 = 0;
    for b in bytes {
        value = (value << 8) | u64::from(b);
    }
    for i in 0..9 {
        if i == 3 || i == 6 {
            out.push('-');
        }
        let idx = (value & 31) as usize;
        out.push(ALPHABET[idx] as char);
        value >>= 5;
    }
    out
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

fn percent_decode(input: &str) -> Result<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(Error::Pairing("truncated percent escape"));
            }
            let hex_str = std::str::from_utf8(&bytes[i + 1..i + 3])
                .map_err(|_| Error::Pairing("invalid percent escape"))?;
            let val = u8::from_str_radix(hex_str, 16)
                .map_err(|_| Error::Pairing("invalid hex in percent escape"))?;
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::Pairing("invalid utf-8 in uri parameter"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn ticket_uri_roundtrip() {
        let pin = format!("spki-sha256:{}", "ab".repeat(32));
        let ticket =
            PairingTicket::generate("quic://relay.example.org:4433".into(), Some(pin)).unwrap();
        let uri = ticket.to_uri();
        assert!(uri.starts_with("recursh://pair?"));
        let parsed = PairingTicket::from_uri(&uri).unwrap();
        assert_eq!(parsed.server_url, ticket.server_url);
        assert_eq!(parsed.pin, ticket.pin);
        assert_eq!(parsed.channel_id, ticket.channel_id);
        assert_eq!(parsed.secret, ticket.secret);
    }
}
