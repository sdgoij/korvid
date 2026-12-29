//! npm SRI integrity parsing and verification (docs/dependencies.md).
//!
//! npm publishes integrity strings as space-separated `<algorithm>-<base64>`
//! tokens. Korvid verifies the strongest supported token (`sha512`, then legacy
//! `sha1`) and reports legacy sha1 so the installer can surface a warning.
//! Unsupported token types are ignored when a supported token is present.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest as _, Sha512};

use crate::DepError;

/// Digest algorithms accepted in npm integrity strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HashAlgorithm {
    Sha512,
    Sha1,
}

impl HashAlgorithm {
    /// The lowercase name used in SRI strings and store directories.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sha512 => "sha512",
            Self::Sha1 => "sha1",
        }
    }

    /// Expected decoded digest length in bytes.
    pub fn digest_len(self) -> usize {
        match self {
            Self::Sha512 => 64,
            Self::Sha1 => 20,
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::Sha1 => 1,
            Self::Sha512 => 2,
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("sha512") {
            Some(Self::Sha512)
        } else if name.eq_ignore_ascii_case("sha1") {
            Some(Self::Sha1)
        } else {
            None
        }
    }
}

/// One selected SRI token: the algorithm, decoded digest and its hex form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Integrity {
    pub algorithm: HashAlgorithm,
    pub digest: Vec<u8>,
    pub hex: String,
}

impl Integrity {
    /// Parse an npm integrity string, selecting the strongest supported token.
    pub fn parse(text: &str) -> Result<Self, DepError> {
        parse_integrity(text)
    }

    /// Whether `data` hashes to this integrity's digest.
    pub fn verify(&self, data: &[u8]) -> bool {
        constant_time_eq(&self.digest, &compute_digest(self.algorithm, data))
    }

    /// The selected digest as lowercase hexadecimal.
    pub fn digest_hex(&self) -> &str {
        &self.hex
    }

    /// Render this integrity as a single SRI token.
    pub fn to_sri(&self) -> String {
        format!("{}-{}", self.algorithm.as_str(), STANDARD.encode(&self.digest))
    }
}

/// The verified algorithm and digest, plus whether legacy sha1 was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIntegrity {
    pub algorithm: HashAlgorithm,
    pub digest_hex: String,
    pub legacy_sha1: bool,
}

impl VerifiedIntegrity {
    /// The verified digest as lowercase hexadecimal.
    pub fn digest_hex(&self) -> &str {
        &self.digest_hex
    }
}

/// Parse an npm integrity string, selecting the strongest supported token.
///
/// `sha512` wins over `sha1`; unsupported algorithms are ignored when at least
/// one supported token remains. Malformed tokens, an empty string, or a string
/// with no supported algorithm are errors.
pub fn parse_integrity(text: &str) -> Result<Integrity, DepError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(integrity_error(text, "integrity string is empty"));
    }
    let mut selected: Option<Integrity> = None;
    let mut unsupported: Vec<String> = Vec::new();
    for token in trimmed.split_whitespace() {
        let Some((algorithm_name, encoded)) = token.split_once('-') else {
            return Err(integrity_error(
                text,
                format!("malformed token `{token}`: expected `<algorithm>-<base64>`"),
            ));
        };
        if algorithm_name.is_empty() || encoded.is_empty() {
            return Err(integrity_error(
                text,
                format!("malformed token `{token}`: algorithm and digest must be non-empty"),
            ));
        }
        let Some(algorithm) = HashAlgorithm::from_name(algorithm_name) else {
            unsupported.push(algorithm_name.to_owned());
            continue;
        };
        let digest = STANDARD
            .decode(encoded)
            .map_err(|error| integrity_error(text, format!("malformed token `{token}`: invalid base64 ({error})")))?;
        let expected_len = algorithm.digest_len();
        if digest.len() != expected_len {
            return Err(integrity_error(
                text,
                format!(
                    "malformed token `{token}`: expected {expected_len} digest bytes for {}, got {}",
                    algorithm.as_str(),
                    digest.len()
                ),
            ));
        }
        let hex = to_hex(&digest);
        let candidate = Integrity { algorithm, digest, hex };
        if selected
            .as_ref()
            .is_none_or(|current| candidate.algorithm.rank() > current.algorithm.rank())
        {
            selected = Some(candidate);
        }
    }
    match selected {
        Some(integrity) => Ok(integrity),
        None if unsupported.is_empty() => Err(integrity_error(text, "integrity string has no supported digest")),
        None => Err(integrity_error(
            text,
            format!("unsupported integrity algorithm(s): {}", unsupported.join(", ")),
        )),
    }
}

/// Verify `data` against an npm integrity string.
pub fn verify_bytes(data: &[u8], integrity: &str) -> Result<VerifiedIntegrity, DepError> {
    let parsed = parse_integrity(integrity)?;
    let actual = compute_digest(parsed.algorithm, data);
    if !constant_time_eq(&parsed.digest, &actual) {
        return Err(DepError::IntegrityMismatch {
            algorithm: parsed.algorithm.as_str().to_owned(),
            expected: parsed.hex,
            actual: to_hex(&actual),
        });
    }
    Ok(VerifiedIntegrity {
        algorithm: parsed.algorithm,
        digest_hex: parsed.hex,
        legacy_sha1: parsed.algorithm == HashAlgorithm::Sha1,
    })
}

/// Lowercase hex of SHA-512(`data`).
pub fn sha512_hex(data: &[u8]) -> String {
    hash_hex(HashAlgorithm::Sha512, data)
}

/// Lowercase hex of SHA-1(`data`), for legacy integrity verification.
pub fn sha1_hex(data: &[u8]) -> String {
    hash_hex(HashAlgorithm::Sha1, data)
}

/// Render `data` as a single `sha512-...` SRI token.
pub fn sri_sha512(data: &[u8]) -> String {
    format!(
        "sha512-{}",
        STANDARD.encode(compute_digest(HashAlgorithm::Sha512, data))
    )
}

/// Render `data` as a single legacy `sha1-...` SRI token.
pub fn sri_sha1(data: &[u8]) -> String {
    format!("sha1-{}", STANDARD.encode(compute_digest(HashAlgorithm::Sha1, data)))
}

/// Lowercase hex of `algorithm` over `data`.
pub fn hash_hex(algorithm: HashAlgorithm, data: &[u8]) -> String {
    to_hex(&compute_digest(algorithm, data))
}

fn integrity_error(value: &str, message: impl Into<String>) -> DepError {
    DepError::Integrity {
        value: value.to_owned(),
        message: message.into(),
    }
}

fn compute_digest(algorithm: HashAlgorithm, data: &[u8]) -> Vec<u8> {
    match algorithm {
        HashAlgorithm::Sha512 => Sha512::digest(data).as_slice().to_vec(),
        HashAlgorithm::Sha1 => sha1_digest(data),
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left_byte, right_byte) in left.iter().zip(right.iter()) {
        difference |= *left_byte ^ *right_byte;
    }
    difference == 0
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    output
}

// Legacy npm packages may publish only a sha1 SRI token. A single in-crate
// SHA-1 avoids another dependency for a hash that is never used for new
// integrity values.
fn sha1_digest(data: &[u8]) -> Vec<u8> {
    let mut state: [u32; 5] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut buffer = Vec::with_capacity(data.len() + 72);
    buffer.extend_from_slice(data);
    buffer.push(0x80);
    while buffer.len() % 64 != 56 {
        buffer.push(0);
    }
    buffer.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in buffer.as_chunks::<64>().0 {
        let mut schedule = [0u32; 80];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            schedule[index] = u32::from_be_bytes(*word);
        }
        for index in 16..80 {
            schedule[index] = (schedule[index - 3] ^ schedule[index - 8] ^ schedule[index - 14] ^ schedule[index - 16])
                .rotate_left(1);
        }

        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        let mut e = state[4];
        for (index, &word) in schedule.iter().enumerate() {
            let (mixed, constant) = match index {
                0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(mixed)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }

    let mut output = Vec::with_capacity(20);
    for word in state {
        output.extend_from_slice(&word.to_be_bytes());
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_known_vectors() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn sha512_matches_a_known_vector() {
        assert_eq!(
            sha512_hex(b"abc"),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }

    #[test]
    fn parses_and_verifies_sha512_integrity() {
        let data = b"package tarball bytes";
        let integrity_text = sri_sha512(data);
        let integrity = match Integrity::parse(&integrity_text) {
            Ok(integrity) => integrity,
            Err(error) => panic!("sha512 integrity should parse: {error}"),
        };
        assert_eq!(integrity.algorithm, HashAlgorithm::Sha512);
        assert_eq!(integrity.digest.len(), 64);
        assert_eq!(integrity.digest_hex(), sha512_hex(data));
        assert_eq!(integrity.to_sri(), integrity_text);
        assert!(integrity.verify(data));
        assert!(!integrity.verify(b"other bytes"));

        let verified = match verify_bytes(data, &integrity_text) {
            Ok(verified) => verified,
            Err(error) => panic!("matching bytes should verify: {error}"),
        };
        assert_eq!(verified.algorithm, HashAlgorithm::Sha512);
        assert_eq!(verified.digest_hex(), sha512_hex(data));
        assert!(!verified.legacy_sha1);
    }

    #[test]
    fn rejects_digest_mismatch() {
        let integrity_text = sri_sha512(b"expected");
        match verify_bytes(b"actual", &integrity_text) {
            Err(DepError::IntegrityMismatch {
                algorithm,
                expected,
                actual,
            }) => {
                assert_eq!(algorithm, "sha512");
                assert_eq!(expected, sha512_hex(b"expected"));
                assert_eq!(actual, sha512_hex(b"actual"));
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("mismatched bytes should fail verification"),
        }
    }

    #[test]
    fn accepts_legacy_sha1_with_warning_flag() {
        let data = b"legacy package";
        let integrity_text = sri_sha1(data);
        let verified = match verify_bytes(data, &integrity_text) {
            Ok(verified) => verified,
            Err(error) => panic!("sha1 integrity should verify: {error}"),
        };
        assert_eq!(verified.algorithm, HashAlgorithm::Sha1);
        assert_eq!(verified.digest_hex(), sha1_hex(data));
        assert!(verified.legacy_sha1);
    }

    #[test]
    fn prefers_sha512_over_sha1_and_ignores_unsupported_tokens() {
        let data = b"multi token";
        let sha1 = STANDARD.encode(compute_digest(HashAlgorithm::Sha1, data));
        let sha512 = STANDARD.encode(compute_digest(HashAlgorithm::Sha512, data));
        let mixed = format!("sha1-{sha1} sha256-AAAA sha512-{sha512}");
        let verified = match verify_bytes(data, &mixed) {
            Ok(verified) => verified,
            Err(error) => panic!("mixed integrity should verify: {error}"),
        };
        assert_eq!(verified.algorithm, HashAlgorithm::Sha512);
        assert_eq!(verified.digest_hex(), sha512_hex(data));
        assert!(!verified.legacy_sha1);

        // Choosing the strongest token deterministically means a stale sha1
        // match cannot override a bad sha512 value.
        let wrong_sha512 = STANDARD.encode(compute_digest(HashAlgorithm::Sha512, b"other"));
        let stale_sha1 = format!("sha1-{sha1} sha512-{wrong_sha512}");
        match verify_bytes(data, &stale_sha1) {
            Err(DepError::IntegrityMismatch { algorithm, .. }) => assert_eq!(algorithm, "sha512"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("bad sha512 should not fall back to sha1"),
        }
    }

    #[test]
    fn rejects_empty_malformed_and_unsupported_integrity() {
        let cases = [
            ("", "empty"),
            ("   ", "empty"),
            ("notanintegrity", "malformed"),
            ("sha512", "malformed"),
            ("sha512-***", "invalid base64"),
            ("sha512-AAAA", "expected 64 digest bytes"),
            ("sha1-AAAA", "expected 20 digest bytes"),
            ("sha256-AAAA", "unsupported"),
        ];
        for (text, expected) in cases {
            match parse_integrity(text) {
                Err(DepError::Integrity { message, .. }) => {
                    assert!(
                        message.contains(expected),
                        "`{message}` should contain `{expected}` for `{text}`"
                    );
                }
                Err(error) => panic!("unexpected error variant for `{text}`: {error}"),
                Ok(_) => panic!("`{text}` should be rejected"),
            }
        }
    }
}
