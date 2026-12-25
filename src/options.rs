//! Fast `parse_options_header` implementation matching `python_multipart`.

use crate::simd::find_byte;

#[inline]
fn trim_sp_tab(bytes: &[u8]) -> &[u8] {
    let mut start = 0;
    let mut end = bytes.len();
    while start < end && (bytes[start] == b' ' || bytes[start] == b'\t') {
        start += 1;
    }
    while end > start && (bytes[end - 1] == b' ' || bytes[end - 1] == b'\t') {
        end -= 1;
    }
    &bytes[start..end]
}

#[inline]
fn latin1_lower_byte(b: u8) -> u8 {
    match b {
        b'A'..=b'Z' | 0xC0..=0xD6 | 0xD8..=0xDE => b + 0x20,
        _ => b,
    }
}

#[inline]
fn to_latin1_lower(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().map(|&b| latin1_lower_byte(b)).collect()
}

fn unquote_and_unescape(val: &[u8]) -> Vec<u8> {
    let inner = &val[1..val.len() - 1];
    if find_byte(inner, b'\\').is_none() {
        return inner.to_vec();
    }
    // Match Python: val[1:-1].replace("\\\\", "\\").replace('\\"', '"')
    let mut pass1 = Vec::with_capacity(inner.len());
    let mut i = 0;
    while i < inner.len() {
        if i + 1 < inner.len() && inner[i] == b'\\' && inner[i + 1] == b'\\' {
            pass1.push(b'\\');
            i += 2;
        } else {
            pass1.push(inner[i]);
            i += 1;
        }
    }
    let mut pass2 = Vec::with_capacity(pass1.len());
    let mut j = 0;
    while j < pass1.len() {
        if j + 1 < pass1.len() && pass1[j] == b'\\' && pass1[j + 1] == b'"' {
            pass2.push(b'"');
            j += 2;
        } else {
            pass2.push(pass1[j]);
            j += 1;
        }
    }
    pass2
}

/// Split on every `;` outside a quoted-string, where a backslash escapes the next byte
/// (RFC 9110 section 5.6.4). Quote and escape state are tracked in one pass, so `\\"` ends
/// the string instead of being mistaken for an escaped quote.
fn split_params(input: &[u8]) -> Vec<&[u8]> {
    let mut segments = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (i, &b) in input.iter().enumerate() {
        if escaped {
            escaped = false;
        } else if quoted && b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            quoted = !quoted;
        } else if b == b';' && !quoted {
            segments.push(&input[start..i]);
            start = i + 1;
        }
    }
    segments.push(&input[start..]);
    segments
}

/// Parsed `(content_type, [(key, value), ...])` options header result.
pub type OptionsHeader = (Vec<u8>, Vec<(Vec<u8>, Vec<u8>)>);

/// Parse a Content-Type / Content-Disposition header into `(ctype, [(key, val), ...])`.
pub fn parse_options_header_bytes(input: &[u8]) -> OptionsHeader {
    if input.is_empty() {
        return (Vec::new(), Vec::new());
    }

    if find_byte(input, b';').is_none() {
        let trimmed = trim_sp_tab(input);
        return (to_latin1_lower(trimmed), Vec::new());
    }

    let segments = split_params(input).into_iter().map(|seg| {
        if let Some(eq_pos) = find_byte(seg, b'=') {
            let k = trim_sp_tab(&seg[..eq_pos]);
            let v = trim_sp_tab(&seg[eq_pos + 1..]);
            (to_latin1_lower(k), v.to_vec(), true)
        } else {
            (trim_sp_tab(seg).to_vec(), Vec::new(), false)
        }
    });

    let mut iter = segments;
    let first = iter.next().unwrap_or_default();
    let ctype = if first.2 {
        // Reconstruct `key=val` if the first segment happened to contain `=`
        let mut combined = first.0;
        combined.push(b'=');
        combined.extend_from_slice(&first.1);
        to_latin1_lower(&combined)
    } else {
        to_latin1_lower(&first.0)
    };

    let mut options = Vec::new();
    for (key, raw_val, has_eq) in iter {
        if key.contains(&b'*') {
            continue;
        }
        let mut val = if has_eq {
            if raw_val.len() >= 2 && raw_val[0] == b'"' && raw_val[raw_val.len() - 1] == b'"' {
                unquote_and_unescape(&raw_val)
            } else {
                raw_val
            }
        } else {
            Vec::new()
        };

        // IE6 full-path workaround
        if key == b"filename"
            && ((val.len() >= 3 && val[1] == b':' && val[2] == b'\\')
                || (val.len() >= 2 && val[0] == b'\\' && val[1] == b'\\'))
        {
            if let Some(last_slash) = val.iter().rposition(|&b| b == b'\\') {
                val = val[last_slash + 1..].to_vec();
            }
        }
        options.push((key, val));
    }

    (ctype, options)
}
