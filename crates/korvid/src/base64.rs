//! Standard base64 for moving binary data across the JSON element
//! description boundary (inline SVG data) and `assets.read`.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(chunk.get(1).copied().unwrap_or(0));
        let third = u32::from(chunk.get(2).copied().unwrap_or(0));
        let packed = (first << 16) | (second << 8) | third;
        out.push(char::from(ALPHABET[((packed >> 18) & 63) as usize]));
        out.push(char::from(ALPHABET[((packed >> 12) & 63) as usize]));
        if chunk.len() > 1 {
            out.push(char::from(ALPHABET[((packed >> 6) & 63) as usize]));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(ALPHABET[(packed & 63) as usize]));
        } else {
            out.push('=');
        }
    }
    out
}

pub(crate) fn decode(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err("invalid base64 length".to_owned());
    }
    let chunk_count = bytes.len() / 4;
    let mut out = Vec::with_capacity(chunk_count * 3);
    for (index, chunk) in bytes.chunks(4).enumerate() {
        let last = index + 1 == chunk_count;
        let a = value(chunk[0]).ok_or_else(|| "invalid base64 character".to_owned())?;
        let b = value(chunk[1]).ok_or_else(|| "invalid base64 character".to_owned())?;
        let pad_c = chunk[2] == b'=';
        let pad_d = chunk[3] == b'=';
        if pad_c && !pad_d {
            return Err("invalid base64 padding".to_owned());
        }
        if (pad_c || pad_d) && !last {
            return Err("base64 padding before the final block".to_owned());
        }
        let c = if pad_c {
            0
        } else {
            value(chunk[2]).ok_or_else(|| "invalid base64 character".to_owned())?
        };
        let d = if pad_d {
            0
        } else {
            value(chunk[3]).ok_or_else(|| "invalid base64 character".to_owned())?
        };
        out.push(((a << 2) | (b >> 4)) as u8);
        if !pad_c {
            out.push((((b & 0x0f) << 4) | (c >> 2)) as u8);
        }
        if !pad_d {
            out.push((((c & 0x03) << 6) | d) as u8);
        }
    }
    Ok(out)
}

fn value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_all_byte_values() {
        let bytes: Vec<u8> = (0..=255).collect();
        let encoded = encode(&bytes);
        assert_eq!(encoded.len(), bytes.len().div_ceil(3) * 4);
        assert_eq!(decode(&encoded), Ok(bytes));
    }

    #[test]
    fn matches_known_vectors() {
        assert_eq!(encode(b""), "");
        assert_eq!(encode(b"f"), "Zg==");
        assert_eq!(encode(b"fo"), "Zm8=");
        assert_eq!(encode(b"foo"), "Zm9v");
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(decode("Zm9vYmFy"), Ok(b"foobar".to_vec()));
        assert_eq!(decode(""), Ok(Vec::new()));
    }

    #[test]
    fn rejects_bad_lengths_padding_and_characters() {
        assert!(decode("Zg").is_err());
        assert!(decode("Zg=").is_err());
        assert!(decode("Zg=a").is_err());
        assert!(decode("Zm9v Zg==").is_err());
        assert!(decode("Zm9v!A==").is_err());
        assert!(decode("Zg==Zg==").is_err());
    }
}
