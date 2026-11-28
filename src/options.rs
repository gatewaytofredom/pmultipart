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
fn trim_start_sp_tab(bytes: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < bytes.len() && (bytes[start] == b' ' || bytes[start] == b'\t') {
        start += 1;
    }
    &bytes[start..]
}

#[inline]
fn trim_end_sp_tab(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && (bytes[end - 1] == b' ' || bytes[end - 1] == b'\t') {
        end -= 1;
    }
    &bytes[..end]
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

/// Count unescaped `"` minus `\"` in `s[ind..end]` matching Python's `_parseparam`.
#[inline]
fn count_unescaped_quotes(s: &[u8], ind: usize, end: usize) -> usize {
    let slice = &s[ind..end];
    let quotes = slice.iter().filter(|&&b| b == b'"').count();
    let mut escaped = 0usize;
    let mut i = 0;
    while i + 1 < slice.len() {
        if slice[i] == b'\\' && slice[i + 1] == b'"' {
            escaped += 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    quotes.saturating_sub(escaped)
}

/// Parsed `(content_type, [(key, value), ...])` options header result.
pub type OptionsHeader = (Vec<u8>, Vec<(Vec<u8>, Vec<u8>)>);

/// Parse a Content-Type / Content-Disposition header into `(ctype, [(key, val), ...])`.
pub fn parse_options_header_bytes(input: &[u8]) -> OptionsHeader {
    if input.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let first_semi = find_byte(input, b';');
    if first_semi.is_none() {
        let trimmed = trim_sp_tab(input);
        return (to_latin1_lower(trimmed), Vec::new());
    }

    // Mimic _parseparam(";" + s) directly on `input` with virtual leading `;`.
    let mut segments: Vec<(Vec<u8>, Vec<u8>, bool)> = Vec::new();
    let mut start: isize = -1; // points to virtual `;` before index 0

    loop {
        let seg_start = (start + 1) as usize;
        let mut end = find_byte(&input[seg_start..], b';').map(|o| seg_start + o);
        let mut ind = seg_start;
        let mut diff = 0usize;
        while let Some(e) = end {
            diff += count_unescaped_quotes(input, ind, e);
            if diff.is_multiple_of(2) {
                break;
            }
            ind = e + 1;
            end = if ind < input.len() {
                find_byte(&input[ind..], b';').map(|o| ind + o)
            } else {
                None
            };
        }
        let seg_end = end.unwrap_or(input.len());
        let seg = &input[seg_start..seg_end];

        if let Some(eq_pos) = find_byte(seg, b'=') {
            let k = trim_start_sp_tab(trim_end_sp_tab(&seg[..eq_pos]));
            let v = trim_end_sp_tab(trim_start_sp_tab(&seg[eq_pos + 1..]));
            segments.push((to_latin1_lower(k), v.to_vec(), true));
        } else {
            let trimmed = trim_sp_tab(seg);
            segments.push((trimmed.to_vec(), Vec::new(), false));
        }

        match end {
            Some(e) => start = e as isize,
            None => break,
        }
    }

    let mut iter = segments.into_iter();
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
