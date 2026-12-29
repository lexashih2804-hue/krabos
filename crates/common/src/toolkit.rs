//! KrabOS Toolkit: 113 allocation-free helpers (math, text, data, time, color).
//! Everything here is `no_std`, panic-free on hostile input and unit-tested on the host.

// ============================================================================
// MATH (25)
// ============================================================================

pub fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

pub fn lcm_u64(a: u64, b: u64) -> Option<u64> {
    if a == 0 || b == 0 {
        return Some(0);
    }
    (a / gcd_u64(a, b)).checked_mul(b)
}

pub fn isqrt_u64(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let bits = 64 - n.leading_zeros();
    let mut x = 1u64 << ((bits + 1) / 2);
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

pub fn ipow_i64(base: i64, exp: u32) -> Option<i64> {
    let mut r: i64 = 1;
    for _ in 0..exp {
        r = r.checked_mul(base)?;
    }
    Some(r)
}

pub fn is_prime(n: u64) -> bool {
    if n < 2 {
        return false;
    }
    if n % 2 == 0 {
        return n == 2;
    }
    let mut d = 3u64;
    while d <= n / d {
        if n % d == 0 {
            return false;
        }
        d += 2;
    }
    true
}

pub fn next_prime(n: u64) -> u64 {
    if n < 2 {
        return 2;
    }
    let mut c = n + 1;
    while !is_prime(c) {
        c = c.saturating_add(1);
        if c == u64::MAX {
            break;
        }
    }
    c
}

pub fn fibonacci(n: u32) -> Option<u64> {
    let (mut a, mut b) = (0u64, 1u64);
    for _ in 0..n {
        let c = a.checked_add(b)?;
        a = b;
        b = c;
    }
    Some(a)
}

pub fn factorial(n: u32) -> Option<u64> {
    let mut r: u64 = 1;
    for i in 2..=n {
        r = r.checked_mul(i as u64)?;
    }
    Some(r)
}

pub fn digit_sum(mut n: u64) -> u32 {
    let mut s = 0;
    while n > 0 {
        s += (n % 10) as u32;
        n /= 10;
    }
    s
}

pub fn digit_count(n: u64) -> u32 {
    if n == 0 {
        return 1;
    }
    let mut c = 0;
    let mut v = n;
    while v > 0 {
        c += 1;
        v /= 10;
    }
    c
}

pub fn reverse_digits(mut n: u64) -> u64 {
    let mut r = 0u64;
    while n > 0 {
        r = r * 10 + n % 10;
        n /= 10;
    }
    r
}

pub fn is_palindrome_number(n: u64) -> bool {
    reverse_digits(n) == n
}

pub fn clamp_i64(v: i64, lo: i64, hi: i64) -> i64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

pub fn sign_i64(v: i64) -> i8 {
    if v > 0 {
        1
    } else if v < 0 {
        -1
    } else {
        0
    }
}

pub fn map_range(v: i64, in_lo: i64, in_hi: i64, out_lo: i64, out_hi: i64) -> i64 {
    if in_lo == in_hi {
        return out_lo;
    }
    let v = clamp_i64(v, in_lo.min(in_hi), in_hi.max(in_lo)) as i128;
    let num = (v - in_lo as i128) * (out_hi as i128 - out_lo as i128);
    let den = in_hi as i128 - in_lo as i128;
    (out_lo as i128 + num / den) as i64
}

pub fn percent_u64(part: u64, whole: u64) -> u64 {
    if whole == 0 {
        return 0;
    }
    (part.min(whole) as u128 * 100 / whole as u128) as u64
}

pub fn round_to_step(v: i64, step: i64) -> i64 {
    if step <= 0 {
        return v;
    }
    let s = step as i128;
    let half = if v >= 0 { s / 2 } else { -s / 2 };
    (((v as i128 + half) / s) * s) as i64
}

pub fn ceil_div(a: u64, b: u64) -> u64 {
    if b == 0 {
        return 0;
    }
    a / b + u64::from(a % b != 0)
}

pub fn sum_u64(values: &[u64]) -> u64 {
    let mut s = 0u64;
    for &v in values {
        s = s.wrapping_add(v);
    }
    s
}

pub fn mean_u64(values: &[u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let mut s = 0u128;
    for &v in values {
        s += v as u128;
    }
    Some((s / values.len() as u128) as u64)
}

pub fn min_u64(values: &[u64]) -> Option<u64> {
    let mut m: Option<u64> = None;
    for &v in values {
        m = Some(match m {
            Some(cur) if cur <= v => cur,
            _ => v,
        });
    }
    m
}

pub fn max_u64(values: &[u64]) -> Option<u64> {
    let mut m: Option<u64> = None;
    for &v in values {
        m = Some(match m {
            Some(cur) if cur >= v => cur,
            _ => v,
        });
    }
    m
}

pub fn median_i64(values: &mut [i64]) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    insertion_sort_i64(values);
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some(((values[mid - 1] as i128 + values[mid] as i128) / 2) as i64)
    }
}

pub fn is_perfect_square(n: u64) -> bool {
    let r = isqrt_u64(n);
    r * r == n
}

pub fn lerp_u8(a: u8, b: u8, t: u8) -> u8 {
    let t = t as u32;
    ((a as u32 * (255 - t) + b as u32 * t + 127) / 255) as u8
}

// ============================================================================
// TEXT (28)
// ============================================================================

fn is_ws(b: u8) -> bool {
    b == b' ' || b == b'\t' || b == b'\n' || b == b'\r'
}

pub fn trim_start_ascii(s: &str) -> &str {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    &s[i..]
}

pub fn trim_end_ascii(s: &str) -> &str {
    let b = s.as_bytes();
    let mut j = b.len();
    while j > 0 && is_ws(b[j - 1]) {
        j -= 1;
    }
    &s[..j]
}

pub fn trim_ascii(s: &str) -> &str {
    trim_end_ascii(trim_start_ascii(s))
}

pub fn eq_ignore_ascii_case(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

pub fn starts_with_ci(haystack: &str, needle: &str) -> bool {
    haystack.as_bytes().len() >= needle.as_bytes().len()
        && eq_ignore_ascii_case(&haystack[..needle.len()], needle)
}

pub fn contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    (0..=h.len() - n.len()).any(|i| h[i..i + n.len()].iter().zip(n).all(|(x, y)| x.eq_ignore_ascii_case(y)))
}

pub fn find_sub(haystack: &str, needle: &str) -> Option<usize> {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() {
        return Some(0);
    }
    if n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| &h[i..i + n.len()] == n)
}

pub fn rfind_sub(haystack: &str, needle: &str) -> Option<usize> {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() {
        return Some(h.len());
    }
    if n.len() > h.len() {
        return None;
    }
    (0..=h.len() - n.len()).rev().find(|&i| &h[i..i + n.len()] == n)
}

pub fn count_occurrences(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    let mut count = 0;
    let mut i = 0;
    while i + n.len() <= h.len() {
        if &h[i..i + n.len()] == n {
            count += 1;
            i += n.len();
        } else {
            i += 1;
        }
    }
    count
}

pub fn parse_u64(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    let b = if b.first() == Some(&b'+') { &b[1..] } else { b };
    if b.is_empty() {
        return None;
    }
    let mut n: u64 = 0;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add((c - b'0') as u64)?;
    }
    Some(n)
}

pub fn parse_i64(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let (neg, b) = match b.first() {
        Some(b'-') => (true, &b[1..]),
        Some(b'+') => (false, &b[1..]),
        _ => (false, b),
    };
    if b.is_empty() {
        return None;
    }
    let mut n: u64 = 0;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add((c - b'0') as u64)?;
    }
    if neg {
        if n > i64::MAX as u64 + 1 {
            None
        } else if n == i64::MAX as u64 + 1 {
            Some(i64::MIN)
        } else {
            Some(-(n as i64))
        }
    } else if n > i64::MAX as u64 {
        None
    } else {
        Some(n as i64)
    }
}

pub fn hex_nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.as_bytes().iter().all(|c| c.is_ascii_digit())
}

pub fn is_ascii_alpha(s: &str) -> bool {
    !s.is_empty() && s.as_bytes().iter().all(|c| c.is_ascii_alphabetic())
}

pub fn word_count(s: &str) -> usize {
    let mut count = 0;
    let mut in_word = false;
    for &c in s.as_bytes() {
        if is_ws(c) {
            in_word = false;
        } else if !in_word {
            in_word = true;
            count += 1;
        }
    }
    count
}

pub fn line_count(s: &str) -> usize {
    if s.is_empty() {
        return 0;
    }
    1 + s.as_bytes().iter().filter(|&&c| c == b'\n').count()
}

pub fn to_upper_ascii(buf: &mut [u8]) -> usize {
    let mut n = 0;
    for b in buf.iter_mut() {
        if b.is_ascii_lowercase() {
            *b = b.to_ascii_uppercase();
        }
        n += 1;
    }
    n
}

pub fn to_lower_ascii(buf: &mut [u8]) -> usize {
    let mut n = 0;
    for b in buf.iter_mut() {
        if b.is_ascii_uppercase() {
            *b = b.to_ascii_lowercase();
        }
        n += 1;
    }
    n
}

pub fn reverse_ascii(buf: &mut [u8]) {
    buf.reverse();
}

fn write_u64_digits(mut n: u64, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 20];
    let mut i = 20;
    loop {
        i -= 1;
        tmp[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let len = 20 - i;
    if out.len() < len {
        return 0;
    }
    out[..len].copy_from_slice(&tmp[i..]);
    len
}

/// Writes `n` right-aligned in `width` digits, zero-padded. Returns bytes written or 0 if `out` is too small.
pub fn format_u64_padded(n: u64, width: usize, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 20];
    let mut i = 20;
    let mut v = n;
    loop {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let len = 20 - i;
    let total = width.max(len);
    if out.len() < total {
        return 0;
    }
    for b in out[..total].iter_mut() {
        *b = b'0';
    }
    out[total - len..total].copy_from_slice(&tmp[i..]);
    total
}

pub fn format_i64(n: i64, out: &mut [u8]) -> usize {
    if n < 0 {
        if out.is_empty() {
            return 0;
        }
        out[0] = b'-';
        let w = write_u64_digits(n.unsigned_abs(), &mut out[1..]);
        if w == 0 {
            return 0;
        }
        w + 1
    } else {
        write_u64_digits(n as u64, out)
    }
}

pub fn format_comma_u64(n: u64, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 20];
    let mut i = 20;
    let mut v = n;
    loop {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let len = 20 - i;
    let total = len + (len - 1) / 3;
    if out.len() < total {
        return 0;
    }
    let mut o = 0;
    for (j, &d) in tmp[i..].iter().enumerate() {
        if j > 0 && (len - j) % 3 == 0 {
            out[o] = b',';
            o += 1;
        }
        out[o] = d;
        o += 1;
    }
    total
}

pub fn bytes_to_hex(data: &[u8], out: &mut [u8]) -> usize {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    if out.len() < data.len() * 2 {
        return 0;
    }
    for (i, &b) in data.iter().enumerate() {
        out[i * 2] = HEX[(b >> 4) as usize];
        out[i * 2 + 1] = HEX[(b & 0x0F) as usize];
    }
    data.len() * 2
}

pub fn hex_to_bytes(input: &str, out: &mut [u8]) -> Option<usize> {
    let b = input.as_bytes();
    if b.len() % 2 != 0 || out.len() < b.len() / 2 {
        return None;
    }
    for i in 0..b.len() / 2 {
        let hi = hex_nibble(b[i * 2])?;
        let lo = hex_nibble(b[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(b.len() / 2)
}

/// Byte-level edit distance. Returns `None` for inputs longer than 63 bytes (fixed stack buffers).
pub fn levenshtein(a: &str, b: &str) -> Option<usize> {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() > 63 || b.len() > 63 {
        return None;
    }
    let mut row = [0usize; 64];
    for j in 0..=b.len() {
        row[j] = j;
    }
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let cur = row[j];
            let cost = usize::from(a[i - 1] != b[j - 1]);
            row[j] = (cur + 1).min(row[j - 1] + 1).min(prev + cost);
            prev = cur;
        }
    }
    Some(row[b.len()])
}

/// Glob matching with `*` (any run) and `?` (one byte).
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (usize::MAX, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = pi;
            pi += 1;
            mark = ti;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

pub fn utf8_char_count(s: &str) -> usize {
    s.chars().count()
}

pub fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

// ============================================================================
// DATA / ALGORITHMS (25)
// ============================================================================

pub fn fnv1a_32(data: &[u8]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for &b in data {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

pub fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

pub fn djb2_hash(data: &[u8]) -> u32 {
    let mut h: u32 = 5381;
    for &b in data {
        h = h.wrapping_mul(33).wrapping_add(b as u32);
    }
    h
}

pub fn murmur3_32(data: &[u8], seed: u32) -> u32 {
    const C1: u32 = 0xCC9E_2D51;
    const C2: u32 = 0x1B87_3593;
    let mut h = seed;
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        let mut k = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        k = k.wrapping_mul(C1);
        k = k.rotate_left(15);
        k = k.wrapping_mul(C2);
        h ^= k;
        h = h.rotate_left(13);
        h = h.wrapping_mul(5).wrapping_add(0xE654_6B64);
    }
    let tail = chunks.remainder();
    if !tail.is_empty() {
        let mut k: u32 = 0;
        for (i, &b) in tail.iter().enumerate() {
            k |= (b as u32) << (i * 8);
        }
        k = k.wrapping_mul(C1);
        k = k.rotate_left(15);
        k = k.wrapping_mul(C2);
        h ^= k;
    }
    h ^= data.len() as u32;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h
}

pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub fn crc8(data: &[u8]) -> u8 {
    let mut crc: u8 = 0;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
        }
    }
    crc
}

pub fn fletcher16(data: &[u8]) -> u16 {
    let (mut s1, mut s2) = (0u32, 0u32);
    for &b in data {
        s1 = (s1 + b as u32) % 255;
        s2 = (s2 + s1) % 255;
    }
    ((s2 << 8) | s1) as u16
}

pub fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

pub fn xor_checksum(data: &[u8]) -> u8 {
    let mut c = 0u8;
    for &b in data {
        c ^= b;
    }
    c
}

pub fn lrc_checksum(data: &[u8]) -> u8 {
    let mut s = 0u8;
    for &b in data {
        s = s.wrapping_add(b);
    }
    s.wrapping_neg()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn base64_encode(data: &[u8], out: &mut [u8]) -> usize {
    let need = data.len().div_ceil(3) * 4;
    if out.len() < need {
        return 0;
    }
    let mut o = 0;
    for c in data.chunks(3) {
        let b0 = c[0] as u32;
        let b1 = if c.len() > 1 { c[1] as u32 } else { 0 };
        let b2 = if c.len() > 2 { c[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out[o] = B64[((n >> 18) & 63) as usize];
        out[o + 1] = B64[((n >> 12) & 63) as usize];
        out[o + 2] = if c.len() > 1 { B64[((n >> 6) & 63) as usize] } else { b'=' };
        out[o + 3] = if c.len() > 2 { B64[(n & 63) as usize] } else { b'=' };
        o += 4;
    }
    need
}

pub fn base64_decode(input: &[u8], out: &mut [u8]) -> Option<usize> {
    if input.len() % 4 != 0 {
        return None;
    }
    let pad = input.iter().rev().take_while(|&&c| c == b'=').count();
    if pad > 2 {
        return None;
    }
    let need = input.len() / 4 * 3 - pad;
    if out.len() < need {
        return None;
    }
    let mut o = 0;
    for (ci, c) in input.chunks(4).enumerate() {
        let last = ci + 1 == input.len() / 4;
        let v = |i: usize| -> Option<u32> {
            let ch = c[i];
            if ch == b'=' {
                if last {
                    Some(0)
                } else {
                    None
                }
            } else {
                Some(b64_val(ch)? as u32)
            }
        };
        let n = (v(0)? << 18) | (v(1)? << 12) | (v(2)? << 6) | v(3)?;
        out[o] = ((n >> 16) & 0xFF) as u8;
        o += 1;
        if !(last && pad >= 2) {
            out[o] = ((n >> 8) & 0xFF) as u8;
            o += 1;
        }
        if !(last && pad >= 1) {
            out[o] = (n & 0xFF) as u8;
            o += 1;
        }
    }
    Some(need)
}

/// RLE as `[count, byte]` pairs with count 1..=255.
pub fn rle_encode(data: &[u8], out: &mut [u8]) -> usize {
    let mut o = 0;
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        let mut run = 1usize;
        while i + run < data.len() && data[i + run] == b && run < 255 {
            run += 1;
        }
        if o + 2 > out.len() {
            return 0;
        }
        out[o] = run as u8;
        out[o + 1] = b;
        o += 2;
        i += run;
    }
    o
}

pub fn rle_decode(data: &[u8], out: &mut [u8]) -> Option<usize> {
    if data.len() % 2 != 0 {
        return None;
    }
    let mut o = 0;
    for pair in data.chunks_exact(2) {
        let (count, b) = (pair[0] as usize, pair[1]);
        if o + count > out.len() {
            return None;
        }
        for slot in &mut out[o..o + count] {
            *slot = b;
        }
        o += count;
    }
    Some(o)
}

pub fn xor_cipher(data: &mut [u8], key: &[u8]) {
    if key.is_empty() {
        return;
    }
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= key[i % key.len()];
    }
}

pub fn caesar_shift(data: &mut [u8], shift: i8) {
    let s = (shift as i32).rem_euclid(26) as u8;
    for b in data.iter_mut() {
        *b = match *b {
            b'a'..=b'z' => b'a' + (*b - b'a' + s) % 26,
            b'A'..=b'Z' => b'A' + (*b - b'A' + s) % 26,
            other => other,
        };
    }
}

pub fn rot13(data: &mut [u8]) {
    caesar_shift(data, 13);
}

pub fn binary_search_i64(sorted: &[i64], target: i64) -> Option<usize> {
    let (mut lo, mut hi) = (0usize, sorted.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match sorted[mid].cmp(&target) {
            core::cmp::Ordering::Equal => return Some(mid),
            core::cmp::Ordering::Less => lo = mid + 1,
            core::cmp::Ordering::Greater => hi = mid,
        }
    }
    None
}

pub fn insertion_sort_i64(values: &mut [i64]) {
    for i in 1..values.len() {
        let key = values[i];
        let mut j = i;
        while j > 0 && values[j - 1] > key {
            values[j] = values[j - 1];
            j -= 1;
        }
        values[j] = key;
    }
}

pub fn sort_desc_i64(values: &mut [i64]) {
    for i in 1..values.len() {
        let key = values[i];
        let mut j = i;
        while j > 0 && values[j - 1] < key {
            values[j] = values[j - 1];
            j -= 1;
        }
        values[j] = key;
    }
}

/// In-place heapsort for unsigned values.
pub fn heapsort_u64(values: &mut [u64]) {
    fn sift_down(v: &mut [u64], mut root: usize, end: usize) {
        loop {
            let child = root * 2 + 1;
            if child >= end {
                break;
            }
            let swap_with = if child + 1 < end && v[child] < v[child + 1] {
                child + 1
            } else {
                child
            };
            if v[root] >= v[swap_with] {
                break;
            }
            v.swap(root, swap_with);
            root = swap_with;
        }
    }
    let n = values.len();
    if n < 2 {
        return;
    }
    for start in (0..n / 2).rev() {
        sift_down(values, start, n);
    }
    for end in (1..n).rev() {
        values.swap(0, end);
        sift_down(values, 0, end);
    }
}

pub fn is_sorted_i64(values: &[i64]) -> bool {
    values.windows(2).all(|w| w[0] <= w[1])
}

pub fn luhn_valid(digits: &str) -> bool {
    if digits.len() < 2 || !is_digits(digits) {
        return false;
    }
    let mut sum = 0u32;
    let mut double = false;
    for &c in digits.as_bytes().iter().rev() {
        let mut d = (c - b'0') as u32;
        if double {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        double = !double;
    }
    sum % 10 == 0
}

pub fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

pub fn lcg_next(state: &mut u64) -> u32 {
    *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*state >> 32) as u32
}

// ============================================================================
// TIME (22)
// ============================================================================

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap_year(year) { 29 } else { 28 },
        _ => 0,
    }
}

pub fn days_in_year(year: i32) -> u16 {
    if is_leap_year(year) { 366 } else { 365 }
}

pub fn is_valid_date(year: i32, month: u8, day: u8) -> bool {
    year >= 1 && (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)
}

pub fn is_valid_time(hour: u8, min: u8, sec: u8) -> bool {
    hour < 24 && min < 60 && sec < 60
}

pub fn day_of_year(year: i32, month: u8, day: u8) -> u16 {
    if !(1..=12).contains(&month) {
        return 0;
    }
    let mut d = day as u16;
    for m in 1..month {
        d += days_in_month(year, m) as u16;
    }
    d
}

pub fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let m = m as i64;
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((y + if m <= 2 { 1 } else { 0 }) as i32, m as u8, d as u8)
}

/// 0 = Monday .. 6 = Sunday.
pub fn weekday(year: i32, month: u8, day: u8) -> u8 {
    (days_from_civil(year, month, day) + 3).rem_euclid(7) as u8
}

fn iso_weeks_in_year(year: i32) -> u8 {
    let jan1 = weekday(year, 1, 1);
    if jan1 == 3 || (jan1 == 2 && is_leap_year(year)) { 53 } else { 52 }
}

/// ISO-8601 week number (1..=53).
pub fn week_of_year_iso(year: i32, month: u8, day: u8) -> u8 {
    let doy = day_of_year(year, month, day) as i32;
    let wd = weekday(year, month, day) as i32;
    let mut w = (doy - wd + 10) / 7;
    if w < 1 {
        w = iso_weeks_in_year(year - 1) as i32;
    } else if w == 53 && iso_weeks_in_year(year) == 52 {
        w = 1;
    }
    w as u8
}

pub fn weekday_name_ru(w: u8) -> &'static str {
    ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"].get(w as usize).copied().unwrap_or("")
}

pub fn weekday_name_en(w: u8) -> &'static str {
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].get(w as usize).copied().unwrap_or("")
}

pub fn month_name_ru(m: u8) -> &'static str {
    [
        "", "Январь", "Февраль", "Март", "Апрель", "Май", "Июнь",
        "Июль", "Август", "Сентябрь", "Октябрь", "Ноябрь", "Декабрь",
    ]
    .get(m as usize)
    .copied()
    .unwrap_or("")
}

pub fn month_name_en(m: u8) -> &'static str {
    [
        "", "January", "February", "March", "April", "May", "June",
        "July", "August", "September", "October", "November", "December",
    ]
    .get(m as usize)
    .copied()
    .unwrap_or("")
}

pub fn time_to_seconds(hour: u8, min: u8, sec: u8) -> u32 {
    hour as u32 * 3600 + min as u32 * 60 + sec as u32
}

pub fn seconds_to_hms(total: u32) -> (u8, u8, u8) {
    let t = total % 86400;
    ((t / 3600) as u8, ((t % 3600) / 60) as u8, (t % 60) as u8)
}

pub fn date_diff_days(y1: i32, m1: u8, d1: u8, y2: i32, m2: u8, d2: u8) -> i64 {
    days_from_civil(y2, m2, d2) - days_from_civil(y1, m1, d1)
}

pub fn add_days(year: i32, month: u8, day: u8, delta: i64) -> (i32, u8, u8) {
    civil_from_days(days_from_civil(year, month, day) + delta)
}

pub fn unix_from_datetime(year: i32, month: u8, day: u8, hour: u8, min: u8, sec: u8) -> i64 {
    days_from_civil(year, month, day) * 86400
        + time_to_seconds(hour, min, sec) as i64
}

pub fn datetime_from_unix(ts: i64) -> (i32, u8, u8, u8, u8, u8) {
    let days = ts.div_euclid(86400);
    let rem = ts.rem_euclid(86400) as u32;
    let (y, m, d) = civil_from_days(days);
    let (h, mi, s) = seconds_to_hms(rem);
    (y, m, d, h, mi, s)
}

/// `YYYY-MM-DD`. Returns bytes written or 0 if `out` is too small.
pub fn format_iso_date(year: i32, month: u8, day: u8, out: &mut [u8]) -> usize {
    let mut buf = [0u8; 10];
    let y = if year < 0 { 0 } else { year as u64 };
    if y > 9999 || format_u64_padded(y, 4, &mut buf[..4]) == 0 {
        return 0;
    }
    buf[4] = b'-';
    if format_u64_padded(month as u64, 2, &mut buf[5..7]) == 0 {
        return 0;
    }
    buf[7] = b'-';
    if format_u64_padded(day as u64, 2, &mut buf[8..10]) == 0 {
        return 0;
    }
    if out.len() < 10 {
        return 0;
    }
    out[..10].copy_from_slice(&buf);
    10
}

/// `HH:MM:SS`. Returns bytes written or 0 if `out` is too small.
pub fn format_iso_time(hour: u8, min: u8, sec: u8, out: &mut [u8]) -> usize {
    let mut buf = [0u8; 8];
    if format_u64_padded(hour as u64, 2, &mut buf[0..2]) == 0
        || format_u64_padded(min as u64, 2, &mut buf[3..5]) == 0
        || format_u64_padded(sec as u64, 2, &mut buf[6..8]) == 0
    {
        return 0;
    }
    buf[2] = b':';
    buf[5] = b':';
    if out.len() < 8 {
        return 0;
    }
    out[..8].copy_from_slice(&buf);
    8
}

// ============================================================================
// COLOR (13)
// ============================================================================

pub fn pack_rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

pub fn unpack_rgb(c: u32) -> (u8, u8, u8) {
    (((c >> 16) & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, (c & 0xFF) as u8)
}

pub fn lerp_color(a: u32, b: u32, t: u8) -> u32 {
    let (ar, ag, ab) = unpack_rgb(a);
    let (br, bg, bb) = unpack_rgb(b);
    pack_rgb(lerp_u8(ar, br, t), lerp_u8(ag, bg, t), lerp_u8(ab, bb, t))
}

pub fn darken(c: u32, percent: u8) -> u32 {
    let p = percent.min(100) as u32;
    let (r, g, b) = unpack_rgb(c);
    pack_rgb((r as u32 * (100 - p) / 100) as u8, (g as u32 * (100 - p) / 100) as u8, (b as u32 * (100 - p) / 100) as u8)
}

pub fn lighten(c: u32, percent: u8) -> u32 {
    lerp_color(c, 0xFFFFFF, ((percent.min(100) as u32 * 255) / 100) as u8)
}

pub fn luminance(c: u32) -> u8 {
    let (r, g, b) = unpack_rgb(c);
    ((299 * r as u32 + 587 * g as u32 + 114 * b as u32) / 1000) as u8
}

pub fn grayscale(c: u32) -> u32 {
    let l = luminance(c);
    pack_rgb(l, l, l)
}

pub fn invert_color(c: u32) -> u32 {
    let (r, g, b) = unpack_rgb(c);
    pack_rgb(255 - r, 255 - g, 255 - b)
}

pub fn rgb888_to_rgb565(c: u32) -> u16 {
    let (r, g, b) = unpack_rgb(c);
    (((r as u16 >> 3) << 11) | ((g as u16 >> 2) << 5) | (b as u16 >> 3)) as u16
}

pub fn rgb565_to_rgb888(v: u16) -> u32 {
    let r = (((v >> 11) & 0x1F) as u32 * 255 / 31) as u8;
    let g = (((v >> 5) & 0x3F) as u32 * 255 / 63) as u8;
    let b = ((v & 0x1F) as u32 * 255 / 31) as u8;
    pack_rgb(r, g, b)
}

/// `h` wraps around 0..=255, `s`/`v` are 0..=255.
pub fn hsv_to_rgb(h: u8, s: u8, v: u8) -> u32 {
    let hh = h as u32 * 6;
    let region = (hh / 256) % 6;
    let f = hh % 256;
    let (v, s) = (v as u32, s as u32);
    let p = v * (255 - s) / 255;
    let q = v * (255 - (s * f / 255)) / 255;
    let t = v * (255 - (s * (255 - f) / 255)) / 255;
    let (r, g, b) = match region {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    pack_rgb(r as u8, g as u8, b as u8)
}

pub fn adjust_saturation(c: u32, percent: u8) -> u32 {
    lerp_color(grayscale(c), c, ((percent.min(100) as u32 * 255) / 100) as u8)
}

pub fn choose_text_color(bg: u32, dark: u32, light: u32) -> u32 {
    if luminance(bg) > 128 { dark } else { light }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;

    #[test]
    fn math_helpers() {
        assert_eq!(gcd_u64(48, 18), 6);
        assert_eq!(lcm_u64(21, 6), Some(42));
        assert_eq!(lcm_u64(u64::MAX, 2), None);
        assert_eq!(isqrt_u64(0), 0);
        assert_eq!(isqrt_u64(15), 3);
        assert_eq!(isqrt_u64(16), 4);
        assert_eq!(isqrt_u64(u64::MAX), 4294967295);
        assert_eq!(ipow_i64(2, 10), Some(1024));
        assert_eq!(ipow_i64(2, 63), None);
        assert!(!is_prime(1) && is_prime(2) && is_prime(97) && !is_prime(561) && is_prime(7919));
        assert_eq!(next_prime(10), 11);
        assert_eq!(fibonacci(10), Some(55));
        assert_eq!(fibonacci(100), None);
        assert_eq!(factorial(20), Some(2_432_902_008_176_640_000));
        assert_eq!(factorial(21), None);
        assert_eq!(digit_sum(9875), 29);
        assert_eq!(digit_count(0), 1);
        assert_eq!(digit_count(1000), 4);
        assert_eq!(reverse_digits(1200), 21);
        assert!(is_palindrome_number(12321) && !is_palindrome_number(123));
        assert_eq!(clamp_i64(150, 0, 100), 100);
        assert_eq!(sign_i64(-5), -1);
        assert_eq!(map_range(50, 0, 100, 0, 255), 127);
        assert_eq!(percent_u64(1, 3), 33);
        assert_eq!(percent_u64(5, 0), 0);
        assert_eq!(round_to_step(1234, 10), 1230);
        assert_eq!(round_to_step(1235, 10), 1240);
        assert_eq!(ceil_div(10, 3), 4);
        assert_eq!(mean_u64(&[2, 4, 6]), Some(4));
        assert_eq!(median_i64(&mut [7, 1, 3]), Some(3));
        assert_eq!(median_i64(&mut [4, 1, 3, 2]), Some(2));
        assert_eq!(min_u64(&[5, 2, 9]), Some(2));
        assert_eq!(max_u64(&[5, 2, 9]), Some(9));
        assert_eq!(sum_u64(&[1, 2, 3]), 6);
        assert!(is_perfect_square(144) && !is_perfect_square(145));
        assert_eq!(lerp_u8(0, 255, 128), 128);
    }

    #[test]
    fn text_helpers() {
        assert_eq!(trim_ascii("  hi \n"), "hi");
        assert_eq!(trim_start_ascii(" hi "), "hi ");
        assert_eq!(trim_end_ascii(" hi "), " hi");
        assert!(eq_ignore_ascii_case("KrabOS", "krabos"));
        assert!(starts_with_ci("KrabOS", "kra"));
        assert!(contains_ci("Hello World", "WORLD"));
        assert_eq!(find_sub("abcabc", "bc"), Some(1));
        assert_eq!(rfind_sub("abcabc", "bc"), Some(4));
        assert_eq!(count_occurrences("aaaa", "aa"), 2);
        assert_eq!(parse_u64("18446744073709551615"), Some(u64::MAX));
        assert_eq!(parse_u64("12x"), None);
        assert_eq!(parse_i64("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(parse_i64("9223372036854775808"), None);
        assert_eq!(hex_nibble(b'F'), Some(15));
        assert!(is_digits("0123") && !is_digits("12a") && is_ascii_alpha("abc"));
        assert_eq!(word_count("  mut  a: i64\t= 1 "), 5);
        assert_eq!(line_count("a\nb"), 2);
        let mut low = *b"krabos";
        to_upper_ascii(&mut low);
        assert_eq!(&low, b"KRABOS");
        to_lower_ascii(&mut low);
        assert_eq!(&low, b"krabos");
        reverse_ascii(&mut low);
        assert_eq!(&low, b"sobark");
        let mut buf = [0u8; 32];
        let n = format_u64_padded(42, 5, &mut buf);
        assert_eq!(&buf[..n], b"00042");
        let n = format_i64(-1234, &mut buf);
        assert_eq!(&buf[..n], b"-1234");
        let n = format_comma_u64(1234567, &mut buf);
        assert_eq!(&buf[..n], b"1,234,567");
        let n = bytes_to_hex(&[0xDE, 0xAD, 0xBE, 0xEF], &mut buf);
        assert_eq!(&buf[..n], b"deadbeef");
        let mut raw = [0u8; 4];
        assert_eq!(hex_to_bytes("deadbeef", &mut raw), Some(4));
        assert_eq!(raw, [0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(hex_to_bytes("abc", &mut raw), None);
        assert_eq!(levenshtein("kitten", "sitting"), Some(3));
        assert!(wildcard_match("*.kb g", "x.kb g"));
        assert!(wildcard_match("*.kbg", "VOLTGRID.kbg"));
        assert!(!wildcard_match("*.kbg", "VOLTGRID.bin"));
        assert!(wildcard_match("KRAB?S", "KRABOS"));
        assert!(!wildcard_match("KRAB?S", "KRAB"));
        assert_eq!(utf8_char_count("Привет"), 6);
        assert_eq!(truncate_chars("Привет", 3), "При");
    }

    #[test]
    fn data_helpers() {
        assert_eq!(fnv1a_32(b""), 0x811C_9DC5);
        assert_eq!(fnv1a_64(b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(djb2_hash(b""), 5381);
        assert_eq!(murmur3_32(b"", 0), 0);
        assert_eq!(murmur3_32(b"hello", 0), 0x248B_FA47);
        assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);
        assert_eq!(fletcher16(b"abcde"), 0xC8F0);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(crc8(b"123456789"), 0xF4);
        assert_eq!(lrc_checksum(&[0x01, 0x02, 0x03]), 0xFA);
        assert_eq!(xor_checksum(&[0xAA, 0x55, 0x0F]), 0xF0);

        let mut enc = [0u8; 64];
        let n = base64_encode(b"KrabOS!", &mut enc);
        assert_eq!(&enc[..n], b"S3JhYk9TIQ==");
        let mut dec = [0u8; 64];
        let m = base64_decode(&enc[..n], &mut dec).unwrap();
        assert_eq!(&dec[..m], b"KrabOS!");
        assert_eq!(base64_decode(b"abc", &mut dec), None);

        let src = b"aaabbc";
        let n = rle_encode(src, &mut enc);
        assert_eq!(&enc[..n], &[3, b'a', 2, b'b', 1, b'c']);
        let m = rle_decode(&enc[..n], &mut dec).unwrap();
        assert_eq!(&dec[..m], src);

        let mut msg = *b"Hello, World!";
        xor_cipher(&mut msg, b"key");
        xor_cipher(&mut msg, b"key");
        assert_eq!(&msg, b"Hello, World!");
        let mut c = *b"Abc xyz!";
        caesar_shift(&mut c, 3);
        assert_eq!(&c, b"Def abc!");
        caesar_shift(&mut c, -3);
        assert_eq!(&c, b"Abc xyz!");
        let mut r = *b"Hello";
        rot13(&mut r);
        assert_eq!(&r, b"Uryyb");

        let sorted = [1i64, 3, 5, 7, 9];
        assert_eq!(binary_search_i64(&sorted, 7), Some(3));
        assert_eq!(binary_search_i64(&sorted, 4), None);
        let mut v = [5i64, -1, 9, 3, 3];
        insertion_sort_i64(&mut v);
        assert_eq!(v, [-1, 3, 3, 5, 9]);
        assert!(is_sorted_i64(&v));
        sort_desc_i64(&mut v);
        assert_eq!(v, [9, 5, 3, 3, -1]);
        let mut u = [9u64, 4, 7, 1, 4, 0];
        heapsort_u64(&mut u);
        assert_eq!(u, [0, 1, 4, 4, 7, 9]);
        assert!(luhn_valid("4539 1488 0343 6467") == false);
        assert!(luhn_valid("4539148803436467"));
        assert!(!luhn_valid("1234"));

        let mut s = 0x1234_5678_9ABC_DEF0;
        let a = xorshift64(&mut s);
        let b = xorshift64(&mut s);
        assert_ne!(a, b);
        assert_ne!(s, 0);
        let mut ls = 1u64;
        assert_ne!(lcg_next(&mut ls), lcg_next(&mut ls));
    }

    #[test]
    fn time_helpers() {
        assert!(is_leap_year(2024) && !is_leap_year(2023) && is_leap_year(2000) && !is_leap_year(1900));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2023, 2), 28);
        assert_eq!(days_in_year(2024), 366);
        assert!(is_valid_date(2026, 12, 27) && !is_valid_date(2026, 2, 29));
        assert!(is_valid_time(23, 59, 59) && !is_valid_time(24, 0, 0));
        assert_eq!(day_of_year(2026, 12, 27), 361);
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(days_from_civil(2026, 12, 27)), (2026, 12, 27));
        assert_eq!(weekday(1970, 1, 1), 3); // Thursday
        assert_eq!(weekday(2026, 12, 27), 6); // Sunday
        assert_eq!(week_of_year_iso(2026, 1, 1), 1);
        assert_eq!(week_of_year_iso(2026, 12, 27), 52);
        assert_eq!(weekday_name_ru(6), "Вс");
        assert_eq!(weekday_name_en(6), "Sun");
        assert_eq!(month_name_ru(12), "Декабрь");
        assert_eq!(month_name_en(12), "December");
        assert_eq!(time_to_seconds(1, 2, 3), 3723);
        assert_eq!(seconds_to_hms(3723), (1, 2, 3));
        assert_eq!(date_diff_days(2026, 12, 27, 2027, 1, 1), 5);
        assert_eq!(add_days(2026, 12, 30, 3), (2027, 1, 2));
        assert_eq!(unix_from_datetime(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(unix_from_datetime(2026, 12, 27, 12, 0, 0), 1_798_372_800);
        assert_eq!(datetime_from_unix(1_798_372_800), (2026, 12, 27, 12, 0, 0));
        assert_eq!(datetime_from_unix(-1), (1969, 12, 31, 23, 59, 59));
        let mut out = [0u8; 16];
        let n = format_iso_date(2026, 12, 27, &mut out);
        assert_eq!(&out[..n], b"2026-12-27");
        let n = format_iso_time(9, 5, 7, &mut out);
        assert_eq!(&out[..n], b"09:05:07");
    }

    #[test]
    fn color_helpers() {
        assert_eq!(pack_rgb(0x12, 0x34, 0x56), 0x123456);
        assert_eq!(unpack_rgb(0x123456), (0x12, 0x34, 0x56));
        assert_eq!(lerp_color(0x000000, 0xFFFFFF, 255), 0xFFFFFF);
        assert_eq!(lerp_color(0x000000, 0xFFFFFF, 0), 0x000000);
        assert_eq!(darken(0xFFFFFF, 50), 0x7F7F7F);
        assert_eq!(lighten(0x000000, 100), 0xFFFFFF);
        assert_eq!(luminance(0xFFFFFF), 255);
        assert_eq!(grayscale(0xFF0000), pack_rgb(76, 76, 76));
        assert_eq!(invert_color(0x123456), 0xEDCBA9);
        let v = rgb888_to_rgb565(0xFF8000);
        let back = rgb565_to_rgb888(v);
        let (r, g, b) = unpack_rgb(back);
        assert!(r > 240 && (120..=135).contains(&g) && b == 0);
        assert_eq!(hsv_to_rgb(0, 255, 255), 0xFF0000);
        let (gr, gg, gb) = unpack_rgb(hsv_to_rgb(85, 255, 255));
        assert!(gr < 4 && gg == 255 && gb == 0);
        let (br, bg, bb) = unpack_rgb(hsv_to_rgb(170, 255, 255));
        assert!(br < 4 && bg < 4 && bb == 255);
        assert_eq!(hsv_to_rgb(0, 0, 255), 0xFFFFFF);
        assert_eq!(adjust_saturation(0xFF0000, 100), 0xFF0000);
        assert_eq!(adjust_saturation(0xFF0000, 0), grayscale(0xFF0000));
        assert_eq!(choose_text_color(0x000000, 0x000000, 0xFFFFFF), 0xFFFFFF);
        assert_eq!(choose_text_color(0xFFFFFF, 0x000000, 0xFFFFFF), 0x000000);
    }
}
