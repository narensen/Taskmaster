//! Linear-time secret redaction for logs, session records, and chat history.
//!
//! [`redact`] scans input in a single pass with zero allocations when nothing
//! matches (`Cow::Borrowed`). It replaces known API key shapes, JWTs, Bearer
//! tokens, PEM blocks, and conversational secret phrases (`"password is X"`,
//! `"pass: X"`, `"otp 123456"`) with `[hidden]` while leaving ordinary prose,
//! file paths, git hashes, and UUIDs untouched.

use std::borrow::Cow;

use serde_json::Value;

pub const HIDDEN: &str = "[hidden]";

/// Redact secrets in `text` in linear time, returning `Cow::Borrowed` when clean.
pub fn redact(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    if len < 6 {
        return Cow::Borrowed(text);
    }

    let mut out: Option<String> = None;
    let mut copied = 0usize;
    let mut i = 0usize;
    let mut pem_end_absent = false;

    while i < len {
        let b = bytes[i];
        // Fast skip non-ASCII bytes; all triggers begin with an ASCII byte.
        if b >= 0x80 {
            i += 1;
            continue;
        }

        // 1. PEM blocks (`-----BEGIN ...-----` ... `-----END ...-----`).
        if b == b'-' && bytes[i..].starts_with(b"-----BEGIN ") {
            if let Some(end) = match_pem_block(text, i, &mut pem_end_absent) {
                emit(&mut out, &mut copied, text, i, end);
                i = end;
                continue;
            }
            i += 11;
            continue;
        }

        let boundary_before =
            i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !boundary_before {
            i += 1;
            continue;
        }

        // 2. Known token prefixes and JWTs.
        if let Some(end) = match_known_token(bytes, i) {
            emit(&mut out, &mut copied, text, i, end);
            i = end;
            continue;
        }

        // 3. `Bearer <value>` (keep `Bearer `, redact only the value).
        if matches!(b, b'B' | b'b')
            && let Some((val_start, val_end)) = match_bearer_value(text, i)
        {
            emit(&mut out, &mut copied, text, val_start, val_end);
            i = val_end;
            continue;
        }

        // 4. Conversational phrases ("password is X", "pass: X", "otp 123456", etc.).
        if b.is_ascii_alphanumeric()
            && let Some((val_start, val_end, next_i)) = match_secret_phrase(text, i)
        {
            emit(&mut out, &mut copied, text, val_start, val_end);
            i = next_i;
            continue;
        }

        i += 1;
    }

    match out {
        None => Cow::Borrowed(text),
        Some(mut buf) => {
            buf.push_str(&text[copied..]);
            Cow::Owned(buf)
        }
    }
}

/// Redact `text` using [`redact`] and also scrub any runtime-registered literal secrets.
pub fn redact_with_runtime(text: &str) -> Cow<'_, str> {
    let first = redact(text);
    let extras = crate::secrets::registered_secrets();
    if extras.is_empty() {
        return first;
    }
    let has_extra = extras.iter().any(|s| s.len() >= 4 && first.contains(s.as_str()));
    if !has_extra {
        return first;
    }
    let mut owned = first.into_owned();
    for secret in &extras {
        if secret.len() >= 4 && owned.contains(secret.as_str()) {
            owned = owned.replace(secret.as_str(), HIDDEN);
        }
    }
    Cow::Owned(owned)
}

/// Recursively redact every string leaf inside a JSON value in place.
/// Returns `true` if any string changed.
pub fn redact_json(value: &mut Value) -> bool {
    match value {
        Value::String(s) => match redact_with_runtime(s) {
            Cow::Borrowed(_) => false,
            Cow::Owned(clean) => {
                *s = clean;
                true
            }
        },
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= redact_json(item);
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for (_, v) in map.iter_mut() {
                changed |= redact_json(v);
            }
            changed
        }
        _ => false,
    }
}

fn emit(out: &mut Option<String>, copied: &mut usize, text: &str, start: usize, end: usize) {
    let buf = out.get_or_insert_with(|| String::with_capacity(text.len()));
    buf.push_str(&text[*copied..start]);
    buf.push_str(HIDDEN);
    *copied = end;
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')
}

fn is_b64url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')
}

fn scan_while(bytes: &[u8], start: usize, pred: impl Fn(u8) -> bool) -> usize {
    let mut pos = start;
    while pos < bytes.len() && pred(bytes[pos]) {
        pos += 1;
    }
    pos
}

/// Match a PEM block starting at `i` (`-----BEGIN <LABEL>-----`).
/// Strictly linear across the whole input: if no `-----END ` exists anywhere ahead,
/// `pem_end_absent` is latched so later `-----BEGIN ` markers never re-scan the tail.
fn match_pem_block(text: &str, start: usize, pem_end_absent: &mut bool) -> Option<usize> {
    let bytes = text.as_bytes();
    let label_start = start + 11; // after "-----BEGIN "
    let max_hdr = (label_start + 64).min(bytes.len());
    let mut j = label_start;
    while j < max_hdr && (bytes[j].is_ascii_uppercase() || bytes[j].is_ascii_digit() || matches!(bytes[j], b' ' | b'-')) {
        if bytes[j..].starts_with(b"-----") {
            break;
        }
        j += 1;
    }
    if j == label_start || !bytes[j..].starts_with(b"-----") {
        return None;
    }
    let label = &text[label_start..j];
    let hdr_end = j + 5;

    if !*pem_end_absent {
        if let Some(rel_end) = text[hdr_end..].find("-----END ") {
            let end_marker = hdr_end + rel_end;
            let end_label_start = end_marker + 9;
            let max_end_hdr = (end_label_start + 64).min(bytes.len());
            let mut k = end_label_start;
            while k < max_end_hdr
                && (bytes[k].is_ascii_uppercase() || bytes[k].is_ascii_digit() || matches!(bytes[k], b' ' | b'-'))
            {
                if bytes[k..].starts_with(b"-----") {
                    return Some(k + 5);
                }
                k += 1;
            }
            if bytes[k..].starts_with(b"-----") {
                return Some(k + 5);
            }
        } else {
            *pem_end_absent = true;
        }
    }

    // Truncated PEM block (e.g., single-line log excerpt without the END trailer).
    let looks_secret_label = label.contains("PRIVATE")
        || label.contains("KEY")
        || label.contains("CERT")
        || label.contains("SECRET")
        || label.contains("PGP");
    if !looks_secret_label {
        return None;
    }
    let mut pos = hdr_end;
    let mut b64_chars = 0usize;
    while pos < bytes.len() {
        let c = bytes[pos];
        if c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=' | b'-' | b'_') {
            b64_chars += 1;
            pos += 1;
        } else if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
            pos += 1;
        } else if c == b'\\' && pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'n' | b'r') {
            pos += 2;
        } else {
            break;
        }
    }
    while pos > hdr_end && matches!(bytes[pos - 1], b' ' | b'\t' | b'\r' | b'\n') {
        pos -= 1;
    }
    if b64_chars >= 12 || label.contains("PRIVATE KEY") {
        Some(pos)
    } else {
        None
    }
}

fn match_known_token(bytes: &[u8], i: usize) -> Option<usize> {
    let rest = &bytes[i..];
    match rest[0] {
        b's' => {
            if rest.starts_with(b"sb_secret_") {
                return match_prefixed(bytes, i, 10, 8, is_token_byte);
            }
            for prefix in [
                &b"sk-ant-"[..],
                &b"sk-proj-"[..],
                &b"sk-svcacct-"[..],
                &b"sk-or-v1-"[..],
                &b"sk_live_"[..],
                &b"sk_test_"[..],
            ] {
                if rest.starts_with(prefix) {
                    return match_prefixed(bytes, i, prefix.len(), 10, is_token_byte);
                }
            }
            if rest.starts_with(b"sk-") {
                let tail_start = i + 3;
                let end = scan_while(bytes, tail_start, is_token_byte);
                let tail = &bytes[tail_start..end];
                if tail.len() >= 16 {
                    let has_digit = tail.iter().any(u8::is_ascii_digit);
                    let has_upper = tail.iter().any(u8::is_ascii_uppercase);
                    let has_dash = tail.contains(&b'-');
                    // Reject pure lowercase kebab-case identifiers like `sk-button-primary-lg`.
                    if has_digit || has_upper || !has_dash {
                        return Some(end);
                    }
                }
            }
            None
        }
        b'r' => {
            for prefix in [&b"rk_live_"[..], &b"rk_test_"[..]] {
                if rest.starts_with(prefix) {
                    return match_prefixed(bytes, i, prefix.len(), 10, is_token_byte);
                }
            }
            None
        }
        b'g' => {
            if rest.starts_with(b"github_pat_") {
                return match_prefixed(bytes, i, 11, 12, |b| b.is_ascii_alphanumeric() || b == b'_');
            }
            if rest.starts_with(b"glpat-") {
                return match_prefixed(bytes, i, 6, 12, is_token_byte);
            }
            if rest.len() >= 4
                && matches!(&rest[..4], b"ghp_" | b"gho_" | b"ghu_" | b"ghs_" | b"ghr_")
            {
                return match_prefixed(bytes, i, 4, 12, |b| b.is_ascii_alphanumeric() || b == b'_');
            }
            None
        }
        b'x' => {
            if rest.len() >= 5
                && &rest[..3] == b"xox"
                && rest[3].is_ascii_lowercase()
                && rest[4] == b'-'
            {
                return match_prefixed(bytes, i, 5, 10, is_token_byte);
            }
            if rest.starts_with(b"xapp-") {
                return match_prefixed(bytes, i, 5, 12, is_token_byte);
            }
            if rest.starts_with(b"xai-") {
                return match_prefixed(bytes, i, 4, 12, is_token_byte);
            }
            None
        }
        b'A' => {
            if rest.starts_with(b"AIza") {
                return match_prefixed(bytes, i, 4, 16, is_token_byte);
            }
            if rest.starts_with(b"AKIA") || rest.starts_with(b"ASIA") {
                let tail_start = i + 4;
                let end = scan_while(bytes, tail_start, |b| {
                    b.is_ascii_uppercase() || b.is_ascii_digit()
                });
                let tail_len = end - tail_start;
                let boundary_after = end == bytes.len()
                    || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
                if (16..=24).contains(&tail_len) && boundary_after {
                    return Some(end);
                }
            }
            None
        }
        b'e' => {
            // JWT: three dot-separated base64url segments starting with `eyJ` (`{"`).
            if rest.starts_with(b"eyJ") {
                let seg1_end = scan_while(bytes, i, is_b64url_byte);
                if seg1_end - i >= 10 && bytes.get(seg1_end) == Some(&b'.') {
                    let seg2_start = seg1_end + 1;
                    let seg2_end = scan_while(bytes, seg2_start, is_b64url_byte);
                    if seg2_end - seg2_start >= 10 && bytes.get(seg2_end) == Some(&b'.') {
                        let seg3_start = seg2_end + 1;
                        let seg3_end =
                            scan_while(bytes, seg3_start, |b| is_b64url_byte(b) || b == b'=');
                        if seg3_end - seg3_start >= 6 {
                            return Some(seg3_end);
                        }
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn match_prefixed(
    bytes: &[u8],
    start: usize,
    prefix_len: usize,
    min_tail: usize,
    pred: impl Fn(u8) -> bool,
) -> Option<usize> {
    let tail_start = start + prefix_len;
    let end = scan_while(bytes, tail_start, pred);
    (end - tail_start >= min_tail).then_some(end)
}

fn starts_with_ignore_ascii_case(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.len() >= needle.len() && bytes[..needle.len()].eq_ignore_ascii_case(needle)
}

fn match_bearer_value(text: &str, i: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    if !starts_with_ignore_ascii_case(&bytes[i..], b"bearer") {
        return None;
    }
    let after = i + 6;
    if after >= bytes.len() || !matches!(bytes[after], b' ' | b'\t') {
        return None;
    }
    let mut val_start = after;
    while val_start < bytes.len() && matches!(bytes[val_start], b' ' | b'\t') {
        val_start += 1;
    }
    if val_start >= bytes.len() || matches!(bytes[val_start], b'[' | b'<') {
        return None;
    }
    let mut val_end = scan_while(bytes, val_start, |b| {
        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'+' | b'/' | b'=')
    });
    while val_end > val_start && matches!(bytes[val_end - 1], b'.' | b',' | b';' | b':') {
        val_end -= 1;
    }
    let tok = &text[val_start..val_end];
    if tok.len() < 6 || is_non_secret_word(tok) {
        return None;
    }

    // Check whether preceded by `Authorization:` (case-insensitive).
    let auth_header = preceded_by_authorization(bytes, i);
    if auth_header {
        return Some((val_start, val_end));
    }

    if tok.len() < 8 {
        return None;
    }
    let has_digit_or_sym = tok.bytes().any(|b| {
        b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b'=')
    });
    let has_mixed_case = tok.bytes().any(|b| b.is_ascii_uppercase())
        && tok.bytes().any(|b| b.is_ascii_lowercase());
    if has_digit_or_sym || has_mixed_case || tok.len() >= 20 {
        Some((val_start, val_end))
    } else {
        None
    }
}

fn preceded_by_authorization(bytes: &[u8], bearer_pos: usize) -> bool {
    let mut j = bearer_pos;
    while j > 0 && matches!(bytes[j - 1], b' ' | b'\t' | b'"' | b'\'') {
        j -= 1;
    }
    if j == 0 || bytes[j - 1] != b':' {
        return false;
    }
    j -= 1;
    while j > 0 && matches!(bytes[j - 1], b' ' | b'\t' | b'"' | b'\'') {
        j -= 1;
    }
    let needle = b"authorization";
    j >= needle.len() && bytes[j - needle.len()..j].eq_ignore_ascii_case(needle)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PhraseKind {
    Password,
    PassExplicit,
    Code { allow_bare_space: bool },
    KeyPhrase,
}

fn keywords_for_first_byte(first: u8) -> &'static [(&'static [u8], PhraseKind)] {
    match first {
        b'p' => &[
            (b"passphrase", PhraseKind::Password),
            (b"password", PhraseKind::Password),
            (b"passwd", PhraseKind::Password),
            (b"passcode", PhraseKind::Code { allow_bare_space: true }),
            (b"pass", PhraseKind::PassExplicit),
            (b"pin_code", PhraseKind::Code { allow_bare_space: true }),
            (b"pin code", PhraseKind::Code { allow_bare_space: true }),
            (b"pincode", PhraseKind::Code { allow_bare_space: true }),
            (b"pin", PhraseKind::Code { allow_bare_space: false }),
            (b"private_key", PhraseKind::KeyPhrase),
            (b"private key", PhraseKind::KeyPhrase),
        ],
        b'o' => &[
            (b"one-time password", PhraseKind::Password),
            (b"one time password", PhraseKind::Password),
            (b"one-time code", PhraseKind::Code { allow_bare_space: true }),
            (b"one time code", PhraseKind::Code { allow_bare_space: true }),
            (b"otp", PhraseKind::Code { allow_bare_space: true }),
        ],
        b'a' => &[
            (b"app_password", PhraseKind::Password),
            (b"app password", PhraseKind::Password),
            (b"access_token", PhraseKind::KeyPhrase),
            (b"access token", PhraseKind::KeyPhrase),
            (b"auth_token", PhraseKind::KeyPhrase),
            (b"auth token", PhraseKind::KeyPhrase),
            (b"api_key", PhraseKind::KeyPhrase),
            (b"api-key", PhraseKind::KeyPhrase),
            (b"api key", PhraseKind::KeyPhrase),
            (b"apikey", PhraseKind::KeyPhrase),
        ],
        b's' => &[
            (b"security code", PhraseKind::Code { allow_bare_space: true }),
            (b"signing_secret", PhraseKind::KeyPhrase),
            (b"signing secret", PhraseKind::KeyPhrase),
            (b"secret_key", PhraseKind::KeyPhrase),
            (b"secret-key", PhraseKind::KeyPhrase),
            (b"secret key", PhraseKind::KeyPhrase),
        ],
        b'r' => &[
            (b"recovery code", PhraseKind::Code { allow_bare_space: true }),
            (b"refresh_token", PhraseKind::KeyPhrase),
            (b"refresh token", PhraseKind::KeyPhrase),
        ],
        b'v' => &[(b"verification code", PhraseKind::Code { allow_bare_space: true })],
        b'b' => &[(b"backup code", PhraseKind::Code { allow_bare_space: true })],
        b'l' => &[(b"login code", PhraseKind::Code { allow_bare_space: true })],
        b't' => &[(b"totp", PhraseKind::Code { allow_bare_space: true })],
        b'2' => &[(b"2fa", PhraseKind::Code { allow_bare_space: true })],
        b'm' => &[(b"mfa", PhraseKind::Code { allow_bare_space: true })],
        b'w' => &[
            (b"webhook_secret", PhraseKind::KeyPhrase),
            (b"webhook secret", PhraseKind::KeyPhrase),
        ],
        b'c' => &[
            (b"client_secret", PhraseKind::KeyPhrase),
            (b"client secret", PhraseKind::KeyPhrase),
        ],
        _ => &[],
    }
}

fn match_secret_phrase(text: &str, i: usize) -> Option<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    let rest = &bytes[i..];
    let candidates = keywords_for_first_byte(rest[0].to_ascii_lowercase());
    if candidates.is_empty() {
        return None;
    }

    let mut matched = None;
    for &(kw, kind) in candidates {
        if starts_with_ignore_ascii_case(rest, kw) {
            let after = i + kw.len();
            let boundary_after = after == bytes.len()
                || !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
            if boundary_after {
                matched = Some((after, kind));
                break;
            }
        }
    }
    let (mut pos, kind) = matched?;

    // Allow optional ` code` right after `otp` / `2fa` / `totp` / `mfa`.
    if matches!(kind, PhraseKind::Code { allow_bare_space: true }) {
        let mut probe = pos;
        while probe < bytes.len() && matches!(bytes[probe], b' ' | b'\t') {
            probe += 1;
        }
        if starts_with_ignore_ascii_case(&bytes[probe..], b"code") {
            let after_code = probe + 4;
            if after_code == bytes.len()
                || !(bytes[after_code].is_ascii_alphanumeric() || bytes[after_code] == b'_')
            {
                pos = after_code;
            }
        }
    }

    // Parse connector: optional closing quote (for JSON keys `"password": "x"`), then `:` / `=`
    // or ` is ` / ` was ` / `'s `, or bare horizontal space when permitted.
    let mut explicit_connector = false;
    let mut p = pos;
    let closed_key_quote = if p < bytes.len() && matches!(bytes[p], b'"' | b'\'') {
        p += 1;
        true
    } else {
        false
    };
    while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
        p += 1;
    }

    if p < bytes.len() && matches!(bytes[p], b':' | b'=') {
        explicit_connector = true;
        p += 1;
        while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
            p += 1;
        }
    } else if !closed_key_quote {
        // Check `'s ` or ` is ` / ` was `
        if starts_with_ignore_ascii_case(&bytes[pos..], b"'s")
            && pos + 2 < bytes.len()
            && matches!(bytes[pos + 2], b' ' | b'\t')
        {
            explicit_connector = true;
            p = pos + 2;
            while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
                p += 1;
            }
        } else if p > pos {
            for verb in [&b"is"[..], &b"was"[..]] {
                if starts_with_ignore_ascii_case(&bytes[p..], verb) {
                    let after_v = p + verb.len();
                    if after_v < bytes.len() && matches!(bytes[after_v], b' ' | b'\t') {
                        explicit_connector = true;
                        p = after_v;
                        while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
                            p += 1;
                        }
                        break;
                    }
                }
            }
        }
    } else {
        return None;
    }

    if !explicit_connector {
        match kind {
            PhraseKind::PassExplicit | PhraseKind::KeyPhrase | PhraseKind::Code { allow_bare_space: false } => {
                return None;
            }
            PhraseKind::Password | PhraseKind::Code { allow_bare_space: true } => {
                // Must have at least one horizontal space between keyword and value.
                if p == pos || p >= bytes.len() {
                    return None;
                }
            }
        }
    }

    if p >= bytes.len() || matches!(bytes[p], b'\r' | b'\n') {
        return None;
    }

    // Extract value (either quoted on the same line, or single unquoted token).
    let (val_start, val_end, next_i, quoted) = if matches!(bytes[p], b'"' | b'\'' | b'`') {
        let q = bytes[p];
        let inner_start = p + 1;
        let mut k = inner_start;
        let mut escaped = false;
        let mut found_end = None;
        while k < bytes.len() && !matches!(bytes[k], b'\r' | b'\n') {
            if escaped {
                escaped = false;
                k += 1;
                continue;
            }
            if bytes[k] == b'\\' {
                escaped = true;
                k += 1;
                continue;
            }
            if bytes[k] == q {
                found_end = Some(k);
                break;
            }
            k += 1;
        }
        let inner_end = found_end?;
        (inner_start, inner_end, inner_end + 1, true)
    } else {
        if matches!(bytes[p], b'[' | b'<') {
            return None;
        }
        let mut end = p;
        for (rel, ch) in text[p..].char_indices() {
            if ch.is_whitespace()
                || matches!(ch, '"' | '\'' | '`' | ',' | ';' | ')' | ']' | '}' | '<' | '>')
            {
                break;
            }
            end = p + rel + ch.len_utf8();
        }
        while end > p && matches!(bytes[end - 1], b'.' | b'?') {
            end -= 1;
        }
        if matches!(kind, PhraseKind::Code { .. }) && end > p && bytes[end - 1] == b'!' {
            end -= 1;
        }
        (p, end, end, false)
    };

    if val_end <= val_start {
        return None;
    }
    let val = &text[val_start..val_end];
    if !is_valid_secret_value(val, kind, explicit_connector, quoted) {
        return None;
    }
    Some((val_start, val_end, next_i))
}

fn is_valid_secret_value(
    val: &str,
    kind: PhraseKind,
    explicit_connector: bool,
    quoted: bool,
) -> bool {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == HIDDEN
        || trimmed.eq_ignore_ascii_case("[redacted]")
        || trimmed.chars().all(|c| matches!(c, '*' | '•' | '.' | 'x' | 'X'))
    {
        return false;
    }
    if looks_like_path_or_url(trimmed) || is_non_secret_word(trimmed) {
        return false;
    }
    match kind {
        PhraseKind::Password => {
            if trimmed.len() < 4 {
                return false;
            }
            if !explicit_connector && !quoted {
                // Bare `password <value>` only matches clearly secret-like tokens (digits/symbols/mixed case)
                // so ordinary phrases like "password manager" or "password reset" never false-hit.
                if trimmed.len() < 6 {
                    return false;
                }
                let has_digit = trimmed.bytes().any(|b| b.is_ascii_digit());
                let has_sym = trimmed.bytes().any(|b| !b.is_ascii_alphanumeric());
                let has_mixed = trimmed.bytes().any(|b| b.is_ascii_uppercase())
                    && trimmed.bytes().any(|b| b.is_ascii_lowercase());
                if !(has_digit || has_sym || has_mixed) || looks_like_uuid(trimmed) {
                    return false;
                }
            }
            true
        }
        PhraseKind::PassExplicit => trimmed.len() >= 4,
        PhraseKind::Code { .. } => {
            (4..=32).contains(&trimmed.len())
                && trimmed.bytes().any(|b| b.is_ascii_digit())
                && !looks_like_iso_date(trimmed)
                && !looks_like_uuid(trimmed)
        }
        PhraseKind::KeyPhrase => {
            trimmed.len() >= 6 && !trimmed.bytes().all(|b| b.is_ascii_digit())
        }
    }
}

fn looks_like_path_or_url(s: &str) -> bool {
    if s.starts_with('/')
        || s.starts_with("./")
        || s.starts_with("../")
        || s.starts_with("~/")
        || s.starts_with("http://")
        || s.starts_with("https://")
    {
        return true;
    }
    let bytes = s.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return true;
    }
    // Relative path like `crates/tm-daemon/src/log.rs`
    if s.contains('/') && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_')) {
        if let Some(last) = s.rsplit('/').next()
            && last.contains('.')
        {
            return true;
        }
        if s.bytes().filter(|&b| b == b'/').count() >= 2 {
            return true;
        }
    }
    false
}

fn looks_like_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn looks_like_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && b.iter()
            .enumerate()
            .all(|(idx, &ch)| matches!(idx, 8 | 13 | 18 | 23) || ch.is_ascii_hexdigit())
}

fn is_non_secret_word(s: &str) -> bool {
    // Stack-allocated ASCII lowercase buffer avoids heap allocation on the hot scan path.
    if s.len() > 20 || !s.is_ascii() {
        return false;
    }
    let mut buf = [0u8; 20];
    for (dst, &src) in buf.iter_mut().zip(s.as_bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    let low = &buf[..s.len()];
    matches!(
        low,
        b"null"
            | b"none"
            | b"nil"
            | b"true"
            | b"false"
            | b"empty"
            | b"unset"
            | b"missing"
            | b"unknown"
            | b"invalid"
            | b"expired"
            | b"required"
            | b"changed"
            | b"updated"
            | b"saved"
            | b"stored"
            | b"cleared"
            | b"removed"
            | b"deleted"
            | b"hidden"
            | b"redacted"
            | b"masked"
            | b"blank"
            | b"optional"
            | b"enabled"
            | b"disabled"
            | b"ok"
            | b"failed"
            | b"failing"
            | b"passed"
            | b"passing"
            | b"error"
            | b"errors"
            | b"warning"
            | b"warnings"
            | b"test"
            | b"tests"
            | b"skip"
            | b"skipped"
            | b"set"
            | b"not"
            | b"here"
            | b"below"
            | b"above"
            | b"attached"
            | b"correct"
            | b"incorrect"
            | b"wrong"
            | b"valid"
            | b"too"
            | b"short"
            | b"long"
            | b"weak"
            | b"strong"
            | b"the"
            | b"a"
            | b"an"
            | b"my"
            | b"your"
            | b"our"
            | b"their"
            | b"this"
            | b"that"
            | b"in"
            | b"on"
            | b"at"
            | b"to"
            | b"for"
            | b"from"
            | b"of"
            | b"with"
            | b"kept"
            | b"sent"
            | b"needed"
            | b"asked"
            | b"reset"
            | b"manager"
            | b"field"
            | b"prompt"
            | b"policy"
            | b"file"
            | b"check"
            | b"input"
            | b"strength"
            | b"change"
            | b"login"
            | b"auth"
            | b"authentication"
            | b"authorization"
            | b"token"
            | b"tokens"
            | b"secret"
            | b"password"
            | b"code"
            | b"string"
            | b"value"
            | b"values"
            | b"format"
            | b"header"
            | b"certificate"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_known_key_shapes_jwts_bearer_and_pem_blocks() {
        let cases = [
            (
                "supabase key sb_secret_abcd1234efgh5678ijkl",
                "supabase key [hidden]",
            ),
            (
                "openai sk-1234567890abcdef1234567890abcdef done",
                "openai [hidden] done",
            ),
            (
                "anthropic sk-ant-api03-abcd1234efgh5678",
                "anthropic [hidden]",
            ),
            (
                "github ghp_1234567890abcdef1234567890abcdef",
                "github [hidden]",
            ),
            (
                "fgpat github_pat_11ABCDEF0123456789_abcdef",
                "fgpat [hidden]",
            ),
            (
                concat!("slack xoxb-", "syntheticfixture"),
                "slack [hidden]",
            ),
            (
                "google AIzaSyD1234567890abcdefGHIJKLMNO",
                "google [hidden]",
            ),
            ("aws AKIAIOSFODNN7EXAMPLE here", "aws [hidden] here"),
            (
                "jwt eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U ok",
                "jwt [hidden] ok",
            ),
            (
                "Authorization: Bearer tok_1234567890abcdef",
                "Authorization: Bearer [hidden]",
            ),
            (
                "before -----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA123456\n-----END RSA PRIVATE KEY----- after",
                "before [hidden] after",
            ),
            (
                "truncated -----BEGIN PRIVATE KEY----- MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgw",
                "truncated [hidden]",
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(redact(input).as_ref(), expected, "input: {input}");
        }
    }

    #[test]
    fn redacts_conversational_secret_phrases_preserving_words() {
        let cases = [
            ("my password is hunter2", "my password is [hidden]"),
            ("My password is hunter2.", "My password is [hidden]."),
            ("pass: s3cr3t!", "pass: [hidden]"),
            ("pass=CorrectHorse99", "pass=[hidden]"),
            ("otp 123456", "otp [hidden]"),
            ("OTP: 987-654 please", "OTP: [hidden] please"),
            ("my 2fa code is 445566.", "my 2fa code is [hidden]."),
            ("pin is 4321", "pin is [hidden]"),
            (
                r#"{"password": "my secret pass"}"#,
                r#"{"password": "[hidden]"}"#,
            ),
            ("api key is custom_key_998877", "api key is [hidden]"),
        ];

        for (input, expected) in cases {
            assert_eq!(redact(input).as_ref(), expected, "input: {input}");
        }
    }

    #[test]
    fn leaves_prose_file_paths_git_hashes_and_uuids_untouched_without_allocating() {
        let clean_cases = [
            "Please check the password policy and reset flow in Settings.",
            "The password is missing or invalid; ask the user again.",
            "Run cargo test to pass the checks and review pass: 12 fail: 0.",
            "Pin this bot to the sidebar and use Bearer authentication.",
            "Read /home/naren/project/crates/tm-daemon/src/redact.rs and ./config.json.",
            "Commit f8b2aac and full hash 4152301a9c2e8f7b6d5e4f3a2b1c0d9e8f7a6b5c.",
            "Thread id dbdf0a10-b072-4095-ab59-c7ce11a69508 completed in 2s.",
            "CSS class sk-button-primary-large and otp screen timeout.",
            "password: /etc/passwd and api_key: true",
            "Check exit code 127 and status code 404 on 2026-12-25.",
        ];

        for input in clean_cases {
            let res = redact(input);
            assert!(
                matches!(res, Cow::Borrowed(_)),
                "expected no false hit for `{input}`, got `{res}`"
            );
            assert_eq!(res.as_ref(), input);
        }
    }

    #[test]
    fn linear_time_on_adversarial_repeated_markers() {
        let pem_spam = "-----BEGIN FAKE----- ".repeat(20_000);
        let start = std::time::Instant::now();
        let res = redact(&pem_spam);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        assert!(matches!(res, Cow::Borrowed(_)));

        let phrase_spam = "password is missing and pass the test; ".repeat(20_000);
        let start2 = std::time::Instant::now();
        let res2 = redact(&phrase_spam);
        assert!(start2.elapsed() < std::time::Duration::from_secs(2));
        assert!(matches!(res2, Cow::Borrowed(_)));
    }
}
