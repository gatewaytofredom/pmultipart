//! SIMD-accelerated byte scanning and HTTP token validation kernels.
//!
//! Runtime dispatch:
//! - `x86_64`: AVX2 (32B/iter) when `is_x86_feature_detected!("avx2")`, otherwise SSE2 (16B/iter).
//! - `aarch64`: NEON (16B/iter).
//! - All other targets / unaligned tails: pure scalar fallback.

/// Compile-time lookup table for RFC 7230 HTTP token characters:
/// `A-Z`, `a-z`, `0-9`, and `!#$%&'*+-.^_`|~`.
pub const TOKEN_LUT: [u8; 256] = {
    let mut lut = [0u8; 256];
    let valid = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!#$%&'*+-.^_`|~";
    let mut i = 0;
    while i < valid.len() {
        lut[valid[i] as usize] = 1;
        i += 1;
    }
    lut
};

/// Pure scalar single-byte search.
#[inline]
pub fn find_byte_scalar(haystack: &[u8], needle: u8) -> Option<usize> {
    haystack.iter().position(|&b| b == needle)
}

/// Pure scalar reverse single-byte search.
#[inline]
pub fn rfind_byte_scalar(haystack: &[u8], needle: u8) -> Option<usize> {
    haystack.iter().rposition(|&b| b == needle)
}

/// Pure scalar subslice search.
#[inline]
pub fn find_subslice_scalar(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() == 1 {
        return find_byte_scalar(haystack, needle[0]);
    }
    if haystack.len() < needle.len() {
        return None;
    }
    let first = needle[0];
    let last = needle[needle.len() - 1];
    let last_off = needle.len() - 1;
    let limit = haystack.len() - needle.len() + 1;
    let mut i = 0;
    while i < limit {
        if haystack[i] == first
            && haystack[i + last_off] == last
            && &haystack[i..i + needle.len()] == needle
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Pure scalar HTTP token character validation.
/// Returns `Some((index, bad_byte))` for the first invalid byte, or `None` if all valid.
#[inline]
pub fn validate_token_chars_scalar(bytes: &[u8]) -> Option<(usize, u8)> {
    for (i, &b) in bytes.iter().enumerate() {
        if TOKEN_LUT[b as usize] == 0 {
            return Some((i, b));
        }
    }
    None
}

/// Fast SIMD-dispatched single-byte search.
#[inline]
pub fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability checked at runtime.
            return unsafe { find_byte_avx2(haystack, needle) };
        }
        // SAFETY: SSE2 is baseline on all x86_64 CPUs.
        unsafe { find_byte_sse2(haystack, needle) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is baseline on all aarch64 CPUs.
        unsafe { find_byte_neon(haystack, needle) }
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        find_byte_scalar(haystack, needle)
    }
}

/// Fast reverse single-byte search.
#[inline]
pub fn rfind_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    rfind_byte_scalar(haystack, needle)
}

/// Fast SIMD-dispatched subslice search.
#[inline]
pub fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() == 1 {
        return find_byte(haystack, needle[0]);
    }
    if haystack.len() < needle.len() {
        return None;
    }

    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability checked at runtime.
            return unsafe { find_subslice_avx2(haystack, needle) };
        }
        // SAFETY: SSE2 is baseline on all x86_64 CPUs.
        unsafe { find_subslice_sse2(haystack, needle) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is baseline on all aarch64 CPUs.
        unsafe { find_subslice_neon(haystack, needle) }
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        find_subslice_scalar(haystack, needle)
    }
}

/// Fast SIMD-dispatched HTTP token character validation.
#[inline]
pub fn validate_token_chars(bytes: &[u8]) -> Option<(usize, u8)> {
    #[cfg(target_arch = "x86_64")]
    {
        if bytes.len() >= 32 && is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability checked at runtime.
            return unsafe { validate_token_chars_avx2(bytes) };
        }
        if bytes.len() >= 16 {
            // SAFETY: SSE2 is baseline on all x86_64 CPUs.
            return unsafe { validate_token_chars_sse2(bytes) };
        }
        validate_token_chars_scalar(bytes)
    }
    #[cfg(target_arch = "aarch64")]
    {
        if bytes.len() >= 16 {
            // SAFETY: NEON is baseline on all aarch64 CPUs.
            return unsafe { validate_token_chars_neon(bytes) };
        }
        validate_token_chars_scalar(bytes)
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        validate_token_chars_scalar(bytes)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn find_byte_sse2(haystack: &[u8], needle: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let v_needle = _mm_set1_epi8(needle as i8);
    let mut i = 0;

    while i + 16 <= len {
        let chunk = _mm_loadu_si128(ptr.add(i) as *const __m128i);
        let eq = _mm_cmpeq_epi8(chunk, v_needle);
        let mask = _mm_movemask_epi8(eq) as u32;
        if mask != 0 {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 16;
    }

    find_byte_scalar(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn find_byte_avx2(haystack: &[u8], needle: u8) -> Option<usize> {
    use std::arch::x86_64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let v_needle = _mm256_set1_epi8(needle as i8);
    let mut i = 0;

    while i + 32 <= len {
        let chunk = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        let eq = _mm256_cmpeq_epi8(chunk, v_needle);
        let mask = _mm256_movemask_epi8(eq) as u32;
        if mask != 0 {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 32;
    }

    find_byte_sse2(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn find_subslice_sse2(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    use std::arch::x86_64::*;

    let nlen = needle.len();
    if haystack.len() < nlen {
        return None;
    }
    let last_off = nlen - 1;
    let limit = haystack.len() - nlen + 1;
    let ptr = haystack.as_ptr();
    let v_first = _mm_set1_epi8(needle[0] as i8);
    let v_last = _mm_set1_epi8(needle[last_off] as i8);
    let mut i = 0;

    while i + 16 <= limit {
        let c_first = _mm_loadu_si128(ptr.add(i) as *const __m128i);
        let c_last = _mm_loadu_si128(ptr.add(i + last_off) as *const __m128i);
        let eq = _mm_and_si128(
            _mm_cmpeq_epi8(c_first, v_first),
            _mm_cmpeq_epi8(c_last, v_last),
        );
        let mut mask = _mm_movemask_epi8(eq) as u32;
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            let pos = i + bit;
            if &haystack[pos..pos + nlen] == needle {
                return Some(pos);
            }
            mask &= mask - 1;
        }
        i += 16;
    }

    find_subslice_scalar(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn find_subslice_avx2(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    use std::arch::x86_64::*;

    let nlen = needle.len();
    if haystack.len() < nlen {
        return None;
    }
    let last_off = nlen - 1;
    let limit = haystack.len() - nlen + 1;
    let ptr = haystack.as_ptr();
    let v_first = _mm256_set1_epi8(needle[0] as i8);
    let v_last = _mm256_set1_epi8(needle[last_off] as i8);
    let mut i = 0;

    while i + 32 <= limit {
        let c_first = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        let c_last = _mm256_loadu_si256(ptr.add(i + last_off) as *const __m256i);
        let eq = _mm256_and_si256(
            _mm256_cmpeq_epi8(c_first, v_first),
            _mm256_cmpeq_epi8(c_last, v_last),
        );
        let mut mask = _mm256_movemask_epi8(eq) as u32;
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            let pos = i + bit;
            if &haystack[pos..pos + nlen] == needle {
                return Some(pos);
            }
            mask &= mask - 1;
        }
        i += 32;
    }

    find_subslice_sse2(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn validate_token_chars_sse2(bytes: &[u8]) -> Option<(usize, u8)> {
    use std::arch::x86_64::*;

    // Fast path checks if all 16 bytes are in [a-zA-Z0-9-].
    // Signed comparison trick: (x - lo) < (hi - lo + 1) in unsigned == (x - lo - 128) < (hi - lo + 1 - 128) in signed.
    let len = bytes.len();
    let ptr = bytes.as_ptr();
    let lower_a = _mm_set1_epi8(b'a'.wrapping_sub(128) as i8);
    let lower_range = _mm_set1_epi8(26u8.wrapping_sub(128) as i8);
    let digit_0 = _mm_set1_epi8(b'0'.wrapping_sub(128) as i8);
    let digit_range = _mm_set1_epi8(10u8.wrapping_sub(128) as i8);
    let hyphen = _mm_set1_epi8(b'-' as i8);
    let case_bit = _mm_set1_epi8(0x20);

    let mut i = 0;
    while i + 16 <= len {
        let chunk = _mm_loadu_si128(ptr.add(i) as *const __m128i);
        let lowered = _mm_or_si128(chunk, case_bit);
        let is_alpha = _mm_cmplt_epi8(_mm_sub_epi8(lowered, lower_a), lower_range);
        let is_digit = _mm_cmplt_epi8(_mm_sub_epi8(chunk, digit_0), digit_range);
        let is_hyphen = _mm_cmpeq_epi8(chunk, hyphen);
        let ok = _mm_or_si128(_mm_or_si128(is_alpha, is_digit), is_hyphen);
        if _mm_movemask_epi8(ok) != 0xFFFF {
            // Either valid punctuation (!#$%&'*+.^_`|~) or an invalid byte.
            if let Some((off, bad)) = validate_token_chars_scalar(&bytes[i..i + 16]) {
                return Some((i + off, bad));
            }
        }
        i += 16;
    }

    validate_token_chars_scalar(&bytes[i..]).map(|(off, bad)| (i + off, bad))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn validate_token_chars_avx2(bytes: &[u8]) -> Option<(usize, u8)> {
    use std::arch::x86_64::*;

    let len = bytes.len();
    let ptr = bytes.as_ptr();
    let lower_a = _mm256_set1_epi8(b'a'.wrapping_sub(128) as i8);
    let lower_range = _mm256_set1_epi8(26u8.wrapping_sub(128) as i8);
    let digit_0 = _mm256_set1_epi8(b'0'.wrapping_sub(128) as i8);
    let digit_range = _mm256_set1_epi8(10u8.wrapping_sub(128) as i8);
    let hyphen = _mm256_set1_epi8(b'-' as i8);
    let case_bit = _mm256_set1_epi8(0x20);

    let mut i = 0;
    while i + 32 <= len {
        let chunk = _mm256_loadu_si256(ptr.add(i) as *const __m256i);
        let lowered = _mm256_or_si256(chunk, case_bit);
        let is_alpha = _mm256_cmpgt_epi8(lower_range, _mm256_sub_epi8(lowered, lower_a));
        let is_digit = _mm256_cmpgt_epi8(digit_range, _mm256_sub_epi8(chunk, digit_0));
        let is_hyphen = _mm256_cmpeq_epi8(chunk, hyphen);
        let ok = _mm256_or_si256(_mm256_or_si256(is_alpha, is_digit), is_hyphen);
        if _mm256_movemask_epi8(ok) as u32 != 0xFFFF_FFFF {
            if let Some((off, bad)) = validate_token_chars_scalar(&bytes[i..i + 32]) {
                return Some((i + off, bad));
            }
        }
        i += 32;
    }

    validate_token_chars_sse2(&bytes[i..]).map(|(off, bad)| (i + off, bad))
}

#[cfg(target_arch = "aarch64")]
#[inline]
unsafe fn neon_movemask(v: std::arch::aarch64::uint8x16_t) -> u16 {
    use std::arch::aarch64::*;
    let bit_mask = vld1q_u8([1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128].as_ptr());
    let masked = vandq_u8(v, bit_mask);
    let lo = vget_low_u8(masked);
    let hi = vget_high_u8(masked);
    let lo_sum = vaddv_u8(lo) as u16;
    let hi_sum = vaddv_u8(hi) as u16;
    lo_sum | (hi_sum << 8)
}

#[cfg(target_arch = "aarch64")]
unsafe fn find_byte_neon(haystack: &[u8], needle: u8) -> Option<usize> {
    use std::arch::aarch64::*;

    let len = haystack.len();
    let ptr = haystack.as_ptr();
    let v_needle = vdupq_n_u8(needle);
    let mut i = 0;

    while i + 64 <= len {
        let c0 = vld1q_u8(ptr.add(i));
        let c1 = vld1q_u8(ptr.add(i + 16));
        let c2 = vld1q_u8(ptr.add(i + 32));
        let c3 = vld1q_u8(ptr.add(i + 48));
        let e0 = vceqq_u8(c0, v_needle);
        let e1 = vceqq_u8(c1, v_needle);
        let e2 = vceqq_u8(c2, v_needle);
        let e3 = vceqq_u8(c3, v_needle);
        let any = vorrq_u8(vorrq_u8(e0, e1), vorrq_u8(e2, e3));
        if vmaxvq_u8(any) != 0 {
            for (k, eq) in [e0, e1, e2, e3].into_iter().enumerate() {
                let mask = neon_movemask(eq);
                if mask != 0 {
                    return Some(i + k * 16 + mask.trailing_zeros() as usize);
                }
            }
        }
        i += 64;
    }

    while i + 16 <= len {
        let chunk = vld1q_u8(ptr.add(i));
        let eq = vceqq_u8(chunk, v_needle);
        let mask = neon_movemask(eq);
        if mask != 0 {
            return Some(i + mask.trailing_zeros() as usize);
        }
        i += 16;
    }

    find_byte_scalar(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(target_arch = "aarch64")]
unsafe fn find_subslice_neon(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    use std::arch::aarch64::*;

    let nlen = needle.len();
    if haystack.len() < nlen {
        return None;
    }
    let last_off = nlen - 1;
    let limit = haystack.len() - nlen + 1;
    let ptr = haystack.as_ptr();
    let v_first = vdupq_n_u8(needle[0]);
    let v_last = vdupq_n_u8(needle[last_off]);
    let mut i = 0;

    while i + 64 <= limit {
        let f0 = vld1q_u8(ptr.add(i));
        let l0 = vld1q_u8(ptr.add(i + last_off));
        let f1 = vld1q_u8(ptr.add(i + 16));
        let l1 = vld1q_u8(ptr.add(i + 16 + last_off));
        let f2 = vld1q_u8(ptr.add(i + 32));
        let l2 = vld1q_u8(ptr.add(i + 32 + last_off));
        let f3 = vld1q_u8(ptr.add(i + 48));
        let l3 = vld1q_u8(ptr.add(i + 48 + last_off));

        let e0 = vandq_u8(vceqq_u8(f0, v_first), vceqq_u8(l0, v_last));
        let e1 = vandq_u8(vceqq_u8(f1, v_first), vceqq_u8(l1, v_last));
        let e2 = vandq_u8(vceqq_u8(f2, v_first), vceqq_u8(l2, v_last));
        let e3 = vandq_u8(vceqq_u8(f3, v_first), vceqq_u8(l3, v_last));
        let any = vorrq_u8(vorrq_u8(e0, e1), vorrq_u8(e2, e3));

        if vmaxvq_u8(any) != 0 {
            for (k, eq) in [e0, e1, e2, e3].into_iter().enumerate() {
                let mut mask = neon_movemask(eq);
                while mask != 0 {
                    let bit = mask.trailing_zeros() as usize;
                    let pos = i + k * 16 + bit;
                    if &haystack[pos..pos + nlen] == needle {
                        return Some(pos);
                    }
                    mask &= mask - 1;
                }
            }
        }
        i += 64;
    }

    while i + 16 <= limit {
        let c_first = vld1q_u8(ptr.add(i));
        let c_last = vld1q_u8(ptr.add(i + last_off));
        let eq = vandq_u8(vceqq_u8(c_first, v_first), vceqq_u8(c_last, v_last));
        let mut mask = neon_movemask(eq);
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            let pos = i + bit;
            if &haystack[pos..pos + nlen] == needle {
                return Some(pos);
            }
            mask &= mask - 1;
        }
        i += 16;
    }

    find_subslice_scalar(&haystack[i..], needle).map(|off| i + off)
}

#[cfg(target_arch = "aarch64")]
unsafe fn validate_token_chars_neon(bytes: &[u8]) -> Option<(usize, u8)> {
    use std::arch::aarch64::*;

    let len = bytes.len();
    let ptr = bytes.as_ptr();
    let v_a = vdupq_n_u8(b'a');
    let v_26 = vdupq_n_u8(26);
    let v_0 = vdupq_n_u8(b'0');
    let v_10 = vdupq_n_u8(10);
    let v_hyphen = vdupq_n_u8(b'-');
    let v_case = vdupq_n_u8(0x20);
    let mut i = 0;

    while i + 16 <= len {
        let chunk = vld1q_u8(ptr.add(i));
        let lowered = vorrq_u8(chunk, v_case);
        let is_alpha = vcltq_u8(vsubq_u8(lowered, v_a), v_26);
        let is_digit = vcltq_u8(vsubq_u8(chunk, v_0), v_10);
        let is_hyphen = vceqq_u8(chunk, v_hyphen);
        let ok = vorrq_u8(vorrq_u8(is_alpha, is_digit), is_hyphen);
        if vminvq_u8(ok) == 0 {
            if let Some((off, bad)) = validate_token_chars_scalar(&bytes[i..i + 16]) {
                return Some((i + off, bad));
            }
        }
        i += 16;
    }

    validate_token_chars_scalar(&bytes[i..]).map(|(off, bad)| (i + off, bad))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_byte_alignment_and_lengths() {
        let mut backing = vec![b'x'; 256];
        for align in 0..32 {
            for len in 0..=128 {
                let slice = &mut backing[align..align + len];
                slice.fill(b'a');
                assert_eq!(find_byte(slice, b'z'), find_byte_scalar(slice, b'z'));
                assert_eq!(find_byte(slice, b'z'), None);

                for pos in 0..len {
                    slice[pos] = b'&';
                    assert_eq!(
                        find_byte(slice, b'&'),
                        find_byte_scalar(slice, b'&'),
                        "align={align} len={len} pos={pos}"
                    );
                    assert_eq!(find_byte(slice, b'&'), Some(pos));
                    slice[pos] = b'a';
                }
            }
        }
    }

    #[test]
    fn test_find_subslice_alignment_and_lengths() {
        let needle = b"\r\n--boundary123";
        let mut backing = vec![b'A'; 320];
        for align in 0..32 {
            for len in 0..=128 {
                let slice = &mut backing[align..align + len];
                slice.fill(b'A');
                assert_eq!(
                    find_subslice(slice, needle),
                    find_subslice_scalar(slice, needle)
                );

                if len >= needle.len() {
                    for pos in 0..=len - needle.len() {
                        slice[pos..pos + needle.len()].copy_from_slice(needle);
                        assert_eq!(
                            find_subslice(slice, needle),
                            find_subslice_scalar(slice, needle),
                            "align={align} len={len} pos={pos}"
                        );
                        assert_eq!(find_subslice(slice, needle), Some(pos));
                        slice[pos..pos + needle.len()].fill(b'A');
                    }
                }
            }
        }
    }

    #[test]
    fn test_validate_token_chars_alignment_and_lengths() {
        let mut backing = vec![b'a'; 256];
        for align in 0..32 {
            for len in 0..=128 {
                let slice = &mut backing[align..align + len];
                slice.fill(b'X');
                assert_eq!(
                    validate_token_chars(slice),
                    validate_token_chars_scalar(slice)
                );
                assert_eq!(validate_token_chars(slice), None);

                for pos in 0..len {
                    for bad in [b' ', b':', b'\r', b'\n', b'\x00', b'/', b'(', 0x80] {
                        slice[pos] = bad;
                        assert_eq!(
                            validate_token_chars(slice),
                            validate_token_chars_scalar(slice),
                            "align={align} len={len} pos={pos} bad={bad}"
                        );
                        assert_eq!(validate_token_chars(slice), Some((pos, bad)));
                        slice[pos] = b'X';
                    }
                }
            }
        }
    }
}
