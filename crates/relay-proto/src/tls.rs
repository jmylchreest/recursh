//! Minimal pure-Rust Ed25519 self-signed X.509 certificate generator and SPKI
//! SHA-256 pin helper for zero-config QUIC/TLS relays.

use crate::{Result, random_bytes};
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

/// Self-signed Ed25519 certificate and PKCS#8 private key in DER form.
#[derive(Debug, Clone)]
pub struct GeneratedCert {
    /// X.509 v3 DER certificate bytes.
    pub cert_der: Vec<u8>,
    /// PKCS#8 v1 DER private key bytes.
    pub key_der: Vec<u8>,
    /// Pin string in `spki-sha256:<hex>` format.
    pub spki_pin: String,
}

// OID 1.3.101.112 (id-Ed25519)
const OID_ED25519: &[u8] = &[0x06, 0x03, 0x2B, 0x65, 0x70];
// OID 2.5.4.3 (commonName)
const OID_CN: &[u8] = &[0x06, 0x03, 0x55, 0x04, 0x03];

impl GeneratedCert {
    /// Generate a fresh self-signed Ed25519 certificate for `common_name`.
    pub fn generate_self_signed(common_name: &str) -> Result<Self> {
        let seed = random_bytes::<32>()?;
        let signing = SigningKey::from_bytes(&seed);
        let pub_bytes = signing.verifying_key().to_bytes();

        let alg_id = der_seq(OID_ED25519);
        let spki = der_seq(&concat(&[&alg_id, &der_bit_string(&pub_bytes)]));
        let spki_pin = spki_sha256_pin(&spki);

        let serial = der_integer(&[0x01]);
        let version = der_tagged(0xA0, &der_integer(&[0x02]));
        let cn_attr = der_seq(&concat(&[OID_CN, &der_utf8_string(common_name)]));
        let name = der_seq(&der_set(&cn_attr));
        // Valid 2025-01-01 to 2049-12-31 UTC (UTCTime).
        let validity = der_seq(&concat(&[
            &der_utc_time(b"250101000000Z"),
            &der_utc_time(b"491231235959Z"),
        ]));

        let tbs = der_seq(&concat(&[
            &version, &serial, &alg_id, &name, &validity, &name, &spki,
        ]));
        let signature = signing.sign(&tbs).to_bytes();
        let cert_der = der_seq(&concat(&[&tbs, &alg_id, &der_bit_string(&signature)]));

        let pkcs8_key = der_octet_string(&seed);
        let key_der = der_seq(&concat(&[
            &der_integer(&[0x00]),
            &alg_id,
            &der_octet_string(&pkcs8_key),
        ]));

        Ok(Self {
            cert_der,
            key_der,
            spki_pin,
        })
    }
}

/// Compute `spki-sha256:<hex>` from DER-encoded `SubjectPublicKeyInfo` bytes.
#[must_use]
pub fn spki_sha256_pin(spki_der: &[u8]) -> String {
    format!("spki-sha256:{}", hex::encode(Sha256::digest(spki_der)))
}

/// Extract the SPKI bytes from a DER-encoded X.509 certificate and compute its pin.
#[must_use]
pub fn cert_spki_pin(cert_der: &[u8]) -> Option<String> {
    let (cert_body, _) = read_tlv(cert_der, 0x30)?;
    let (tbs_body, _) = read_tlv(cert_body, 0x30)?;
    let mut rest = tbs_body;
    // Optional explicit [0] version.
    if rest.first() == Some(&0xA0) {
        let (_, next) = read_tlv(rest, 0xA0)?;
        rest = next;
    }
    // serialNumber, signature, issuer, validity, subject.
    for expected in [0x02, 0x30, 0x30, 0x30, 0x30] {
        let (_, next) = read_tlv(rest, expected)?;
        rest = next;
    }
    // subjectPublicKeyInfo (full TLV including header).
    let (spki_body, after_spki) = read_tlv(rest, 0x30)?;
    let spki_len = rest.len().checked_sub(after_spki.len())?;
    let _ = spki_body;
    Some(spki_sha256_pin(&rest[..spki_len]))
}

fn read_tlv(input: &[u8], expected_tag: u8) -> Option<(&[u8], &[u8])> {
    if input.first() != Some(&expected_tag) {
        return None;
    }
    let len_byte = *input.get(1)?;
    let (len, header_len) = if len_byte & 0x80 == 0 {
        (len_byte as usize, 2)
    } else {
        let n = (len_byte & 0x7F) as usize;
        if n == 0 || n > 4 || input.len() < 2 + n {
            return None;
        }
        let mut l = 0usize;
        for b in &input[2..2 + n] {
            l = (l << 8) | (*b as usize);
        }
        (l, 2 + n)
    };
    let end = header_len.checked_add(len)?;
    if end > input.len() {
        return None;
    }
    Some((&input[header_len..end], &input[end..]))
}

fn concat(parts: &[&[u8]]) -> Vec<u8> {
    let total = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(total);
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(tag);
    if body.len() < 128 {
        #[allow(clippy::cast_possible_truncation)]
        out.push(body.len() as u8);
    } else {
        let len_bytes = body.len().to_be_bytes();
        let first_nz = len_bytes
            .iter()
            .position(|b| *b != 0)
            .unwrap_or(len_bytes.len() - 1);
        let slice = &len_bytes[first_nz..];
        #[allow(clippy::cast_possible_truncation)]
        out.push(0x80 | (slice.len() as u8));
        out.extend_from_slice(slice);
    }
    out.extend_from_slice(body);
    out
}

fn der_seq(body: &[u8]) -> Vec<u8> {
    der_tlv(0x30, body)
}
fn der_set(body: &[u8]) -> Vec<u8> {
    der_tlv(0x31, body)
}
fn der_tagged(tag: u8, body: &[u8]) -> Vec<u8> {
    der_tlv(tag, body)
}
fn der_integer(body: &[u8]) -> Vec<u8> {
    der_tlv(0x02, body)
}
fn der_octet_string(body: &[u8]) -> Vec<u8> {
    der_tlv(0x04, body)
}
fn der_utf8_string(s: &str) -> Vec<u8> {
    der_tlv(0x0C, s.as_bytes())
}
fn der_utc_time(body: &[u8]) -> Vec<u8> {
    der_tlv(0x17, body)
}
fn der_bit_string(body: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(1 + body.len());
    inner.push(0x00);
    inner.extend_from_slice(body);
    der_tlv(0x03, &inner)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn generated_cert_pin_matches_extracted_pin() {
        let cert = GeneratedCert::generate_self_signed("recursh-relay").unwrap();
        assert!(cert.spki_pin.starts_with("spki-sha256:"));
        let extracted = cert_spki_pin(&cert.cert_der).unwrap();
        assert_eq!(extracted, cert.spki_pin);
    }
}
