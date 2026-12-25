//! Codes of an authenticator app (RFC 6238) and signatures of passkeys
//! (`WebAuthn`, ES256 and RS256). The arithmetic is done by `ring`.

use crate::error::{Error, Result};
use ring::rand::SecureRandom;
use ring::{digest, hmac, signature};
use std::fmt::Write as _;

/// The start of every P-256 key as browsers hand it out (SPKI); the point
/// follows.
const P256: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Random bytes from the system.
pub fn bytes<const N: usize>() -> Result<[u8; N]> {
    let mut data = [0; N];
    ring::rand::SystemRandom::new()
        .fill(&mut data)
        .map_err(|_| Error::failure("the system gives no random numbers"))?;
    Ok(data)
}

/// 256 random bits as text.
pub fn random() -> Result<String> {
    Ok(to_base64(&bytes::<32>()?))
}

pub fn hash(data: &[u8]) -> String {
    to_base64(digest::digest(&digest::SHA256, data).as_ref())
}

fn encode(data: &[u8], bits: u32, letters: &[u8]) -> String {
    let (mut out, mut held, mut have) = (String::new(), 0_u32, 0);
    for byte in data {
        held = (held << 8) | u32::from(*byte);
        have += 8;
        while have >= bits {
            have -= bits;
            out.push(char::from(letters[(held >> have) as usize % letters.len()]));
        }
        held &= (1 << have) - 1;
    }
    if have > 0 {
        out.push(char::from(
            letters[(held << (bits - have)) as usize % letters.len()],
        ));
    }
    out
}

fn decode(text: &str, bits: u32, letters: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut held, mut have) = (Vec::new(), 0_u32, 0);
    for byte in text.trim_end_matches('=').bytes() {
        let value = letters.iter().position(|l| *l == byte)?;
        held = (held << bits) | u32::try_from(value).ok()?;
        have += bits;
        if have >= 8 {
            have -= 8;
            out.push(u8::try_from((held >> have) & 0xff).ok()?);
        }
        held &= (1 << have) - 1;
    }
    Some(out)
}

pub fn to_base64(data: &[u8]) -> String {
    encode(data, 6, BASE64)
}

pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    decode(text, 6, BASE64)
}

pub fn to_base32(data: &[u8]) -> String {
    encode(data, 5, BASE32)
}

pub fn from_base32(text: &str) -> Option<Vec<u8>> {
    decode(text, 5, BASE32)
}

/// The six digits of one time step.
pub fn code(secret: &[u8], step: i64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let tag = tag.as_ref();
    let at = usize::from(tag[tag.len() - 1] & 15);
    let number = tag[at..at + 4]
        .iter()
        .fold(0_u32, |n, b| (n << 8) | u32::from(*b))
        & 0x7fff_ffff;
    let mut text = String::new();
    let _ = write!(text, "{:06}", number % 1_000_000);
    text
}

/// Compares without telling by the time where the difference is.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// Names an RSA key in SPKI form.
const RSA: [u8; 15] = [
    0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
];

/// The content of a DER value whose length takes two bytes, as it does for
/// every RSA key from 2048 bits.
fn long(tag: u8, data: &[u8]) -> Option<&[u8]> {
    let [first, 0x82, high, low, rest @ ..] = data else {
        return None;
    };
    (*first == tag && rest.len() == usize::from(u16::from_be_bytes([*high, *low]))).then_some(rest)
}

/// The key to keep, from the SPKI form of a browser: the point of a P-256 key,
/// or the key of RSA from 2048 bits.
pub fn public(spki: &[u8]) -> Option<Vec<u8>> {
    if let Some(point) = spki.strip_prefix(&P256) {
        return (point.len() == 65 && point[0] == 4).then(|| point.to_vec());
    }
    let bits = long(0x30, spki)?.strip_prefix(&RSA)?;
    let key = long(0x03, bits)?.strip_prefix(&[0])?;
    long(0x30, key).map(|_| key.to_vec())
}

/// Whether a passkey signed this answer for our host, after it checked the
/// person (PIN, finger, face).
pub fn signed(key: &[u8], host: &str, auth: &[u8], client: &[u8], signature: &[u8]) -> bool {
    const PRESENT_AND_VERIFIED: u8 = 0b101;
    let ours = digest::digest(&digest::SHA256, host.as_bytes());
    if auth.len() < 37
        || auth[..32] != *ours.as_ref()
        || auth[32] & PRESENT_AND_VERIFIED != PRESENT_AND_VERIFIED
    {
        return false;
    }
    let mut text = auth.to_vec();
    text.extend_from_slice(digest::digest(&digest::SHA256, client).as_ref());
    // A point starts with 4, the DER form of an RSA key with 0x30.
    let kind: &dyn signature::VerificationAlgorithm = match key.first() {
        Some(4) => &signature::ECDSA_P256_SHA256_ASN1,
        _ => &signature::RSA_PKCS1_2048_8192_SHA256,
    };
    signature::UnparsedPublicKey::new(kind, key)
        .verify(&text, signature)
        .is_ok()
}
