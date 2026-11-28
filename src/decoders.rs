//! Base64 and Quoted-Printable streaming decoders matching `python_multipart.decoders`.

const B64_INVALID: u8 = 0xFF;
const B64_PAD: u8 = 0xFE;

const B64_LUT: [u8; 256] = {
    let mut lut = [B64_INVALID; 256];
    let mut i = 0u8;
    while i < 26 {
        lut[(b'A' + i) as usize] = i;
        lut[(b'a' + i) as usize] = i + 26;
        i += 1;
    }
    let mut d = 0u8;
    while d < 10 {
        lut[(b'0' + d) as usize] = d + 52;
        d += 1;
    }
    lut[b'+' as usize] = 62;
    lut[b'/' as usize] = 63;
    lut[b'=' as usize] = B64_PAD;
    lut
};

/// Error returned when base64 input is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Base64DecodeError;

/// Decode base64 bytes matching Python's `base64.b64decode(val)` (non-validate mode:
/// skips non-base64 bytes, handles `=` padding).
/// Returns `Err(Base64DecodeError)` on invalid base64 (e.g. length % 4 == 1 or invalid padding).
pub fn decode_base64_block(input: &[u8]) -> Result<Vec<u8>, Base64DecodeError> {
    let mut clean = Vec::with_capacity(input.len());
    for &b in input {
        let v = B64_LUT[b as usize];
        if v != B64_INVALID {
            clean.push(b);
        }
    }
    // Python's binascii.a2b_base64 stops at '=' padding or errors if length % 4 == 1.
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 4 == 1 {
        return Err(Base64DecodeError);
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3 + 3);
    let mut i = 0;
    while i + 4 <= clean.len() {
        let a = B64_LUT[clean[i] as usize];
        let b = B64_LUT[clean[i + 1] as usize];
        let c = B64_LUT[clean[i + 2] as usize];
        let d = B64_LUT[clean[i + 3] as usize];
        if a == B64_PAD || b == B64_PAD {
            return Err(Base64DecodeError);
        }
        out.push((a << 2) | (b >> 4));
        if c == B64_PAD {
            if d != B64_PAD {
                return Err(Base64DecodeError);
            }
            return Ok(out);
        }
        out.push((b << 4) | (c >> 2));
        if d == B64_PAD {
            return Ok(out);
        }
        out.push((c << 6) | d);
        i += 4;
    }
    // Remaining 2 or 3 chars without padding (Python's binascii.a2b_base64 allows unpadded?
    // Actually base64.b64decode requires multiple of 4 or stops at '=').
    if i < clean.len() {
        return Err(Base64DecodeError);
    }
    Ok(out)
}

#[inline]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// Decode quoted-printable bytes matching Python's `binascii.a2b_qp(data)`.
pub fn decode_qp(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let c = input[i];
        if c == b'=' {
            if i + 1 >= input.len() {
                break;
            }
            if input[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if input[i + 1] == b'\r' {
                if i + 2 < input.len() && input[i + 2] == b'\n' {
                    i += 3;
                } else {
                    i += 2;
                }
                continue;
            }
            if i + 2 < input.len() {
                if let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
            out.push(b'=');
            i += 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}
