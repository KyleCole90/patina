//! The part of `routes::auth::crypto` other areas use; the rest is in
//! rust/crates/web-auth/src/routes/auth/crypto.rs.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256, Sha512};

pub const SCRYPT_DEFAULT_COST: &str = "4000$8$1$";

/// `CanvasSlug::CHARS` (`gems/canvas_slug/lib/canvas_slug.rb`).
pub const SLUG_CHARS: &[u8] = b"2346789acefhkmntruvwxyzABCDEFGHJKLMNPQRTUVWXYZ";
// Note: exact order from Ruby CHARS doesn't affect security, only the character set:
// %w[2 3 4 6 7 8 9 a c e f h k m n r t u v w x y z A B C D E F G H J K L M N P Q R T U V W X Y Z]
// Let's keep the exact Ruby order anyway.
pub const SLUG_CHARS_EXACT: &[u8] = b"2346789acefhkmnrtuvwxyzABCDEFGHJKLMNPQRTUVWXYZ";

/// Constant-time byte slice equality.
pub fn secure_compare(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Generate `n` cryptographically random bytes.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).expect("OS randomness");
    out
}

/// Lowercase hex encoding.
pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Decode hex string (Ruby `[str].pack('H*')` semantics for valid hex).
pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().div_ceil(2));
    let nibble = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut i = 0;
    while i < bytes.len() {
        let hi = nibble(bytes[i])?;
        let lo = if i + 1 < bytes.len() {
            nibble(bytes[i + 1])?
        } else {
            0
        };
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

/// `SecureRandom.hex(n)` -> `2*n` lowercase hex chars.
pub fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).expect("OS randomness");
    hex_encode(&buf)
}

/// `CanvasSlug.generate(purpose, length)` using uniform rejection sampling over `SLUG_CHARS_EXACT`.
pub fn canvas_slug(purpose: Option<&str>, length: usize) -> String {
    let n = SLUG_CHARS_EXACT.len(); // 46
    let limit = (256 / n) * n; // 230
    let mut out = String::with_capacity(purpose.map_or(0, |p| p.len() + 1) + length);
    if let Some(p) = purpose {
        out.push_str(p);
        out.push('-');
    }
    let mut buf = [0u8; 64];
    let mut count = 0;
    while count < length {
        getrandom::fill(&mut buf).expect("OS randomness");
        for &byte in &buf {
            if (byte as usize) < limit {
                out.push(SLUG_CHARS_EXACT[(byte as usize) % n] as char);
                count += 1;
                if count == length {
                    break;
                }
            }
        }
    }
    let _ = SLUG_CHARS;
    out
}

/// `Authlogic::Random.friendly_token` (20-char alphanumeric, used for `password_salt`,
/// `single_access_token`, `perishable_token`).
pub fn friendly_token(length: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let n = CHARS.len(); // 62
    let limit = (256 / n) * n; // 248
    let mut out = String::with_capacity(length);
    let mut buf = [0u8; 32];
    while out.len() < length {
        getrandom::fill(&mut buf).expect("OS randomness");
        for &b in &buf {
            if (b as usize) < limit {
                out.push(CHARS[(b as usize) % n] as char);
                if out.len() == length {
                    break;
                }
            }
        }
    }
    out
}

/// `Authlogic::Random.hex_token` (128 hex chars = 64 random bytes, used for `persistence_token`).
pub fn authlogic_hex_token() -> String {
    random_hex(64)
}

/// `Authlogic::CryptoProviders::Sha512.encrypt(password, salt)` (20 stretches, join_token = nil).
pub fn sha512_encrypt(password: &str, salt: &str) -> String {
    let mut digest = format!("{password}{salt}");
    for _ in 0..20 {
        digest = hex_encode(&Sha512::digest(digest.as_bytes()));
    }
    digest
}

/// `Authlogic::CryptoProviders::Sha512.matches?(crypted, password, salt)`.
pub fn sha512_matches(crypted: &str, password: &str, salt: &str) -> bool {
    if crypted.len() != 128 || !crypted.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let computed = sha512_encrypt(password, salt);
    secure_compare(computed.as_bytes(), crypted.to_ascii_lowercase().as_bytes())
}

/// `ScryptProvider.new("4000$8$1$").encrypt(password, password_salt)`.
/// Produces `"4000$8$1$<64-hex-salt>$<64-hex-digest>"` identical to Ruby's `SCrypt::Password.create`.
pub fn scrypt_encrypt(password: &str, password_salt: &str) -> String {
    let raw_salt = random_bytes::<32>();
    let salt_hex = hex_encode(&raw_salt);
    let full_salt = format!("{SCRYPT_DEFAULT_COST}{salt_hex}");
    let secret = format!("{password}{password_salt}");
    let processed_salt = strip_leading_zero_pairs(&salt_hex);
    let salt_bytes = hex_decode(processed_salt).expect("valid hex");
    let dk = scrypt_kdf(secret.as_bytes(), &salt_bytes, 0x4000, 8, 1, 32)
        .expect("scrypt default params are valid");
    format!("{full_salt}${}", hex_encode(&dk))
}

/// `ScryptProvider.matches?(crypted_password, password, password_salt)`.
/// Exact match with Ruby `scrypt` gem's `SCrypt::Password.new(hash) == (password + password_salt)`.
pub fn scrypt_matches(hash: &str, password: &str, password_salt: &str) -> bool {
    let parts: Vec<&str> = hash.split('$').collect();
    if parts.len() != 5 {
        return false;
    }
    let (n_hex, r_hex, p_hex, salt_only, expected_hex) =
        (parts[0], parts[1], parts[2], parts[3], parts[4]);
    if !(16..=64).contains(&salt_only.len()) || !(32..=1024).contains(&expected_hex.len()) {
        return false;
    }
    let (Ok(n), Ok(r), Ok(p)) = (
        u64::from_str_radix(n_hex, 16),
        u32::from_str_radix(r_hex, 16),
        u32::from_str_radix(p_hex, 16),
    ) else {
        return false;
    };
    // Guard against absurd cost values (DoS protection).
    if !n.is_power_of_two() || n < 2 || n > (1 << 20) || r == 0 || r > 64 || p == 0 || p > 16 {
        return false;
    }
    let secret = format!("{password}{password_salt}");
    if salt_only.len() == 40 {
        // Old-style hash: "#{salt}$#{Digest::SHA1.hexdigest(scrypt(secret, salt, cost, 256))}"
        let full_salt = format!("{n_hex}${r_hex}${p_hex}${salt_only}");
        let Ok(dk) = scrypt_kdf(secret.as_bytes(), full_salt.as_bytes(), n, r, p, 256) else {
            return false;
        };
        let digest = hex_encode(&sha1_digest(&dk));
        return secure_compare(digest.as_bytes(), expected_hex.as_bytes());
    }
    if !expected_hex.len().is_multiple_of(2) {
        return false;
    }
    let key_len = expected_hex.len() / 2;
    let processed = strip_leading_zero_pairs(salt_only);
    let Some(salt_bytes) = hex_decode(processed) else {
        return false;
    };
    let Ok(dk) = scrypt_kdf(secret.as_bytes(), &salt_bytes, n, r, p, key_len) else {
        return false;
    };
    let computed_hex = hex_encode(&dk);
    secure_compare(computed_hex.as_bytes(), expected_hex.as_bytes())
}

/// Ruby's `salt_only.sub(/^(00)+/, '')`.
pub fn strip_leading_zero_pairs(s: &str) -> &str {
    let mut cur = s;
    while let Some(rest) = cur.strip_prefix("00") {
        cur = rest;
    }
    cur
}

/// `Pseudonym#valid_ssha?` (`app/models/pseudonym.rb:660`).
pub fn valid_ssha(sis_ssha: &str, plaintext_password: &str) -> bool {
    if plaintext_password.is_empty() || sis_ssha.is_empty() {
        return false;
    }
    let b64 = sis_ssha.strip_prefix("{SSHA}").unwrap_or(sis_ssha);
    let cleaned: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let Ok(decoded) = STANDARD.decode(cleaned) else {
        return false;
    };
    if decoded.len() < 40 {
        return false;
    }
    let digest_hex = &decoded[..40];
    let salt = &decoded[40..];
    let mut input = Vec::with_capacity(plaintext_password.len() + salt.len());
    input.extend_from_slice(plaintext_password.as_bytes());
    input.extend_from_slice(salt);
    let computed = hex_encode(&sha1_digest(&input));
    secure_compare(digest_hex, computed.as_bytes())
}

/// Verify a Canvas pseudonym password against all supported Authlogic providers:
/// 1. `{SSHA}` if `password_auto_generated && sis_ssha.is_some()`
/// 2. Primary `ScryptProvider("4000$8$1$")`
/// 3. Transition `Authlogic::CryptoProviders::Sha512`
/// Returns `(matched, needs_rehash_to_scrypt)`.
pub fn verify_pseudonym_password(
    crypted_password: &str,
    password_salt: &str,
    sis_ssha: Option<&str>,
    password_auto_generated: bool,
    plaintext: &str,
) -> (bool, bool) {
    if plaintext.is_empty() {
        return (false, false);
    }
    if password_auto_generated
        && let Some(ssha) = sis_ssha
        && valid_ssha(ssha, plaintext)
    {
        return (true, false);
    }
    if scrypt_matches(crypted_password, plaintext, password_salt) {
        let needs_rehash = !crypted_password.starts_with(SCRYPT_DEFAULT_COST);
        return (true, needs_rehash);
    }
    if sha512_matches(crypted_password, plaintext, password_salt) {
        return (true, true);
    }
    (false, false)
}

/// `Pseudonym.normalize` raised `Net::IMAP::StringPrep::ProhibitedCodepoint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProhibitedCodepoint(pub &'static str);

impl ProhibitedCodepoint {
    /// Ruby's exception, raised before any write.
    pub fn raised(&self) -> crate::api::Fallback {
        crate::api::Fallback::raised(
            "Net::IMAP::StringPrep::ProhibitedCodepoint",
            format!("String contains a prohibited codepoint: {}", self.0),
        )
    }
}

impl From<ProhibitedCodepoint> for crate::api::Fallback {
    fn from(e: ProhibitedCodepoint) -> Self {
        e.raised()
    }
}

/// `Pseudonym.normalize`: `Net::IMAP::StringPrep.stringprep` with the RFC 4518
/// "Nothings" and "Spaces" maps and B.2 case folding, NFKC, the A.1, C.3,
/// C.4, C.5 and U+FFFD prohibitions, then `FOLD_SPACES_REGEX` and
/// `TRIM_REGEX`.
pub fn normalize_unique_id(unique_id: &str) -> Result<String, ProhibitedCodepoint> {
    use stringprep::tables;
    use unicode_normalization::UnicodeNormalization;
    if let Some(ascii) = normalize_unique_id_ascii(unique_id) {
        return Ok(ascii);
    }
    // `MAP_TO_NOTHING`
    let nothing = |c: char| {
        matches!(c,
            '\u{00ad}' | '\u{1806}' | '\u{034f}' | '\u{180b}'..='\u{180d}' | '\u{fe00}'..='\u{fe0f}' | '\u{fffc}'
            | '\u{0000}'..='\u{0008}' | '\u{000e}'..='\u{001f}' | '\u{007f}'..='\u{0084}' | '\u{0086}'..='\u{009f}'
            | '\u{06dd}' | '\u{070f}' | '\u{180e}' | '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2063}' | '\u{206a}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
            | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}' | '\u{200b}')
    };
    // `MAP_TO_SPACE`
    let space = |c: char| {
        matches!(c,
            '\u{0009}'..='\u{000d}' | '\u{0085}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
            | '\u{2028}'..='\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
    };
    // each map runs over the whole string in turn
    let mapped: String = unique_id.chars().filter(|&c| !nothing(c)).map(|c| if space(c) { ' ' } else { c }).collect();
    let mapped: String = mapped.chars().flat_map(tables::case_fold_for_nfkc).collect();
    let s: String = mapped.nfkc().collect();
    // the first prohibited table, in the order given
    let checks: [(&'static str, fn(char) -> bool); 5] = [
        ("Unassigned code points in Unicode 3.2 [A.1]", tables::unassigned_code_point),
        ("Private use [C.3]", tables::private_use),
        ("Non-character code points [C.4]", tables::non_character_code_point),
        ("Surrogate codes [C.5]", tables::surrogate_code),
        ("(?-mix:\\ufffd)", |c| c == '\u{fffd}'),
    ];
    if let Some((table, _)) = checks.iter().find(|(_, f)| s.chars().any(f)) {
        return Err(ProhibitedCodepoint(table));
    }
    // `FOLD_SPACES_REGEX`: a run of spaces, each not followed by a combining
    // mark that Unicode 3.2 had (with RFC 4518 Appendix A's changes), is one space
    let mark = |c: char| {
        !matches!(c, '\u{05bd}' | '\u{1885}' | '\u{1886}')
            && !tables::unassigned_code_point(c)
            && (unicode_normalization::char::is_combining_mark(c) || matches!(c, '\u{06de}' | '\u{094e}' | '\u{094f}'))
    };
    let chars: Vec<char> = s.chars().collect();
    let mut folded = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let foldable = |j: usize| chars[j] == ' ' && !chars.get(j + 1).is_some_and(|&n| mark(n));
        if foldable(i) {
            while i < chars.len() && foldable(i) {
                i += 1;
            }
            folded.push(' ');
        } else {
            folded.push(chars[i]);
            i += 1;
        }
    }
    // `TRIM_REGEX = /\A ?([^ ].*?) ?\z/`
    let body = folded.strip_prefix(' ').unwrap_or(&folded);
    if !body.starts_with(' ') && !body.is_empty() {
        let body = body.strip_suffix(' ').filter(|b| !b.is_empty()).unwrap_or(body);
        return Ok(body.to_string());
    }
    Ok(folded)
}

/// `Pseudonym.normalize` for printable ASCII strings (returns `None` if non-ASCII
/// Unicode normalization / RFC 4518 stringprep is needed; [`normalize_unique_id`]
/// does both).
pub fn normalize_unique_id_ascii(unique_id: &str) -> Option<String> {
    if !unique_id.is_ascii() {
        return None;
    }
    let mut out = String::with_capacity(unique_id.len());
    let mut last_space = false;
    for b in unique_id.bytes() {
        match b {
            // RFC 4518 Nothings (ASCII control chars 0x00..=0x08, 0x0e..=0x1f, 0x7f)
            0x00..=0x08 | 0x0e..=0x1f | 0x7f => {}
            // RFC 4518 Spaces (0x09..=0x0d, 0x20) -> collapse runs to single space
            0x09..=0x0d | 0x20 => {
                if !last_space {
                    out.push(' ');
                    last_space = true;
                }
            }
            // Case folding (B.2)
            _ => {
                out.push((b as char).to_ascii_lowercase());
                last_space = false;
            }
        }
    }
    // TRIM_REGEX = /\A ?([^ ].*?) ?\z/: trim single leading/trailing space only if non-space exists
    if out.bytes().any(|b| b != b' ') {
        let trimmed = out.strip_prefix(' ').unwrap_or(&out);
        let trimmed = trimmed.strip_suffix(' ').unwrap_or(trimmed);
        Some(trimmed.to_string())
    } else {
        Some(out)
    }
}

// ============================================================================
// Pure-Rust RFC 7914 scrypt implementation (using hmac + sha2 already in tree)
// ============================================================================

pub fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], out: &mut [u8]) {
    type HmacSha256 = Hmac<Sha256>;
    let mut block_idx = 1u32;
    for chunk in out.chunks_mut(32) {
        let mut mac = HmacSha256::new_from_slice(password).expect("HMAC accepts any key size");
        mac.update(salt);
        mac.update(&block_idx.to_be_bytes());
        let u = mac.finalize().into_bytes();
        chunk.copy_from_slice(&u[..chunk.len()]);
        block_idx += 1;
    }
}

#[inline]
pub fn salsa20_8(b: &mut [u32; 16]) {
    let mut x = *b;
    macro_rules! qr {
        ($a:expr, $b:expr, $c:expr, $d:expr) => {
            x[$b] ^= x[$a].wrapping_add(x[$d]).rotate_left(7);
            x[$c] ^= x[$b].wrapping_add(x[$a]).rotate_left(9);
            x[$d] ^= x[$c].wrapping_add(x[$b]).rotate_left(13);
            x[$a] ^= x[$d].wrapping_add(x[$c]).rotate_left(18);
        };
    }
    for _ in 0..4 {
        // Column rounds
        qr!(0, 4, 8, 12);
        qr!(5, 9, 13, 1);
        qr!(10, 14, 2, 6);
        qr!(15, 3, 7, 11);
        // Row rounds
        qr!(0, 1, 2, 3);
        qr!(5, 6, 7, 4);
        qr!(10, 11, 8, 9);
        qr!(15, 12, 13, 14);
    }
    for i in 0..16 {
        b[i] = b[i].wrapping_add(x[i]);
    }
}

pub fn block_mix(b: &[u32], out: &mut [u32], r: usize) {
    let mut x = [0u32; 16];
    let last_start = (2 * r - 1) * 16;
    x.copy_from_slice(&b[last_start..last_start + 16]);
    for i in 0..(2 * r) {
        let src = &b[i * 16..(i + 1) * 16];
        for j in 0..16 {
            x[j] ^= src[j];
        }
        salsa20_8(&mut x);
        let dst_block = if i % 2 == 0 { i / 2 } else { r + i / 2 };
        out[dst_block * 16..(dst_block + 1) * 16].copy_from_slice(&x);
    }
}

pub fn ro_mix(b: &mut [u32], n: usize, r: usize) {
    let block_words = 32 * r;
    let mut v = vec![0u32; n * block_words];
    let mut x = b.to_vec();
    let mut y = vec![0u32; block_words];
    for i in 0..n {
        v[i * block_words..(i + 1) * block_words].copy_from_slice(&x);
        block_mix(&x, &mut y, r);
        std::mem::swap(&mut x, &mut y);
    }
    let mask = n - 1;
    let j_offset = (2 * r - 1) * 16;
    for _ in 0..n {
        let j = (x[j_offset] as usize) & mask;
        let vj = &v[j * block_words..(j + 1) * block_words];
        for k in 0..block_words {
            x[k] ^= vj[k];
        }
        block_mix(&x, &mut y, r);
        std::mem::swap(&mut x, &mut y);
    }
    b.copy_from_slice(&x);
}

pub fn scrypt_kdf(
    password: &[u8],
    salt: &[u8],
    n: u64,
    r: u32,
    p: u32,
    dk_len: usize,
) -> Result<Vec<u8>, &'static str> {
    if !n.is_power_of_two() || n < 2 || r == 0 || p == 0 || dk_len == 0 {
        return Err("invalid scrypt parameters");
    }
    let n_usize = usize::try_from(n).map_err(|_| "n overflow")?;
    let r_usize = r as usize;
    let p_usize = p as usize;
    let block_bytes = 128usize
        .checked_mul(r_usize)
        .ok_or("block_bytes overflow")?;
    let total_bytes = block_bytes
        .checked_mul(p_usize)
        .ok_or("total_bytes overflow")?;

    let mut b_bytes = vec![0u8; total_bytes];
    pbkdf2_hmac_sha256(password, salt, &mut b_bytes);

    let block_words = 32 * r_usize;
    let mut b_words = vec![0u32; block_words];
    for i in 0..p_usize {
        let slice = &mut b_bytes[i * block_bytes..(i + 1) * block_bytes];
        for (w, chunk) in b_words.iter_mut().zip(slice.chunks_exact(4)) {
            *w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        ro_mix(&mut b_words, n_usize, r_usize);
        for (w, chunk) in b_words.iter().zip(slice.chunks_exact_mut(4)) {
            chunk.copy_from_slice(&w.to_le_bytes());
        }
    }

    let mut out = vec![0u8; dk_len];
    pbkdf2_hmac_sha256(password, &b_bytes, &mut out);
    Ok(out)
}

// ============================================================================
// Pure-Rust RFC 3174 SHA-1 (only used for legacy {SSHA} & old-style scrypt)
// ============================================================================

pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in msg.chunks_exact(64) {
        for (i, b) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}
