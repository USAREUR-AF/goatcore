//! `PortalError`: what a portal call returns when it fails, with secrets
//! redacted from the body it quotes.

use super::*;

#[derive(Debug, Error)]
pub enum PortalError {
    #[error("portal client disabled (empty base url or api key)")]
    Disabled,
    /// Non-2xx with no usable body. `path` is the request's URL path (never
    /// the query, which can carry a token) and `retry_after` the raw
    /// `Retry-After` header when the portal sent one (a 429 or a 503 names
    /// when to come back). Both are empty for an error built without a
    /// response; construct through [`PortalError::http`].
    #[error("portal returned {status} for {path}")]
    Http {
        status: StatusCode,
        path: String,
        retry_after: Option<String>,
    },
    /// HTTP 404 on a lookup whose 404 means "the vendor or topic is not
    /// registered". `path` as for `Http`.
    #[error("portal vendor or topic not found ({path})")]
    NotFound { path: String },
    #[error("network or parse error: {0}")]
    Transient(String),
    /// The portal answered (2xx) but the body did not deserialize into the
    /// shape this build expects — a response-contract mismatch, not an
    /// unreachable portal. Kept distinct from `Transient` so the CLI can
    /// surface `E_PORTAL_BAD_RESPONSE` ("upgrade goat") instead of the
    /// misleading `E_PORTAL_UNREACHABLE`. The `goat schema show` decode
    /// break (proto_source map vs String) was exactly this class.
    #[error("portal returned an undecodable response body: {0}")]
    Decode(String),

    /// Non-2xx where the portal's error body was captured. The server's
    /// `error.message` names the actual objection (e.g. which workload has
    /// no mesh-group derivation), where a bare `Http` forces the CLI into a
    /// status-code guess-list that ends "the server's message names which
    /// one" — without showing it. `Http` remains for call sites that have
    /// not migrated to body capture.
    ///
    /// `code` is the onboard-API envelope's `error.code`
    /// (`ops/goat-id-console` `onboardError`) when the body carried one. It
    /// tells apart refusals that share a status — `operator_only`,
    /// `self_only`, `not_sponsor` are all 403 — where the status alone
    /// cannot.
    #[error("portal returned {status} for {path}: {message}")]
    HttpWithBody {
        status: StatusCode,
        code: Option<String>,
        message: String,
        path: String,
        retry_after: Option<String>,
    },
}

/// The longest `Retry-After` value carried. The header is a number of seconds
/// or an HTTP date; anything longer is not one of those and is dropped.
const RETRY_AFTER_CAP: usize = 64;

fn retry_after_of(resp: &reqwest::Response) -> Option<String> {
    let v = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    (!v.is_empty() && v.len() <= RETRY_AFTER_CAP).then(|| v.to_string())
}

impl PortalError {
    /// A non-2xx answer with no body worth salvaging, carrying the request
    /// path and any `Retry-After` so the CLI can say which call was refused
    /// and when to retry.
    pub fn http(status: StatusCode, resp: &reqwest::Response) -> Self {
        PortalError::Http {
            status,
            path: resp.url().path().to_string(),
            retry_after: retry_after_of(resp),
        }
    }

    /// A 404 whose meaning is "not registered", carrying the request path.
    pub fn not_found(resp: &reqwest::Response) -> Self {
        PortalError::NotFound {
            path: resp.url().path().to_string(),
        }
    }

    /// A bare status with no request behind it, for callers and tests that
    /// synthesize a refusal.
    pub fn status(status: StatusCode) -> Self {
        PortalError::Http {
            status,
            path: String::new(),
            retry_after: None,
        }
    }

    /// The request path behind an HTTP-shaped error; empty when unknown.
    pub fn path(&self) -> &str {
        match self {
            PortalError::Http { path, .. }
            | PortalError::HttpWithBody { path, .. }
            | PortalError::NotFound { path } => path,
            _ => "",
        }
    }

    /// The portal's `Retry-After`, when it sent one.
    pub fn retry_after(&self) -> Option<&str> {
        match self {
            PortalError::Http { retry_after, .. }
            | PortalError::HttpWithBody { retry_after, .. } => retry_after.as_deref(),
            _ => None,
        }
    }

    /// The HTTP status behind either refusal shape. Mappers key their
    /// status-specific guidance off this so the bare and body-carrying
    /// variants cannot drift apart — an arm written against `http_status`
    /// covers both by construction.
    pub fn http_status(&self) -> Option<StatusCode> {
        match self {
            PortalError::Http { status, .. } | PortalError::HttpWithBody { status, .. } => {
                Some(*status)
            }
            _ => None,
        }
    }

    /// The server's own message, when a non-2xx body carried a usable one.
    /// Mappers append this UNDER their curated guidance rather than
    /// replacing it: the guidance explains the refusal class, the server
    /// names the instance.
    pub fn server_message(&self) -> Option<&str> {
        match self {
            PortalError::HttpWithBody { message, .. } => Some(message.as_str()),
            _ => None,
        }
    }

    /// The onboard-API refusal code (`error.code`), when the body carried one.
    pub fn error_code(&self) -> Option<&str> {
        match self {
            PortalError::HttpWithBody { code, .. } => code.as_deref(),
            _ => None,
        }
    }
}

/// Consume a non-2xx response, salvaging the portal's error message when the
/// body carries a usable one. Falls back to the bare `Http` variant on an
/// empty, opaque, or unreadable body, so status-keyed handling still applies.
pub(super) async fn non_2xx(resp: reqwest::Response) -> PortalError {
    let status = resp.status();
    let path = resp.url().path().to_string();
    let retry_after = retry_after_of(&resp);
    let body = read_capped(resp, ERROR_BODY_CAP).await;
    let text = body.as_deref().map(String::from_utf8_lossy);
    match text.as_deref().and_then(salvage_message) {
        Some(message) => PortalError::HttpWithBody {
            status,
            code: text.as_deref().and_then(salvage_code),
            message,
            path,
            retry_after,
        },
        None => PortalError::Http {
            status,
            path,
            retry_after,
        },
    }
}

/// The onboard-API envelope's `error.code`, when it is a plain identifier.
/// A mapper matches on it, so anything else (empty, long, or carrying
/// characters outside `[a-z0-9_]`) is dropped rather than shown or matched.
fn salvage_code(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    // The legacy envelope's `error.code`, else the RFC 9457 body's top-level
    // `code` (the portal sends both today).
    let code = v
        .pointer("/error/code")
        .or_else(|| v.get("code"))?
        .as_str()?;
    let plain = !code.is_empty()
        && code.len() <= 64
        && code
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    plain.then(|| code.to_string())
}

/// How much of a non-2xx body is pulled off the wire. Salvage keeps at most
/// 400 characters, so nothing past this can reach the operator; a refusal
/// answered with a huge body is not buffered whole for it.
const ERROR_BODY_CAP: usize = 64 * 1024;

/// The first `cap` bytes of the body, or `None` when it could not be read.
/// The read stops at the cap rather than draining the rest; the cut may land
/// inside a multi-byte character, which the lossy decode above renders as
/// U+FFFD at the very end of a text the 400-character cap discards anyway.
async fn read_capped(mut resp: reqwest::Response, cap: usize) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        let room = cap - buf.len();
        buf.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if buf.len() >= cap {
            break;
        }
    }
    Some(buf)
}

/// Extract the portal's own error message from a non-2xx body, if usable.
/// Pure — decoupled from the HTTP client so every shape is unit-testable.
/// Recognized: `{"error":{"message":…}}`, `{"error":"…"}`, `{"message":"…"}`,
/// a bare JSON string (`"quota exceeded"`), or plain text (HTML is refused;
/// JSON without a message field salvages nothing rather than dumping raw
/// JSON). The result is sanitized for terminal display: control and format
/// characters collapse to spaces (a body cannot smuggle ANSI, reorder the
/// text with a bidi override, or hide text behind zero-width and tag
/// characters), anything shaped like an echoed bearer credential or an
/// `op_`/`vp_` API key is redacted, and the text is capped at 400
/// characters plus an ellipsis marking the cut.
fn salvage_message(body: &str) -> Option<String> {
    let raw = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => v
            .pointer("/error/message")
            .and_then(serde_json::Value::as_str)
            .or_else(|| v.get("error").and_then(serde_json::Value::as_str))
            .or_else(|| v.get("message").and_then(serde_json::Value::as_str))
            // The portal answers with RFC 7807 problem JSON; its human line is `detail`.
            .or_else(|| v.get("detail").and_then(serde_json::Value::as_str))
            .or_else(|| v.as_str())
            .map(str::to_string)?,
        Err(_) => {
            let t = body.trim();
            if t.is_empty() || t.starts_with('<') {
                return None;
            }
            t.to_string()
        }
    };
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || is_format(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let redacted = redact_api_keys(&redact_bearer(&cleaned));
    let trimmed = redacted.trim();
    let capped: String = if trimmed.chars().count() > 400 {
        trimmed.chars().take(400).chain("…".chars()).collect()
    } else {
        trimmed.to_string()
    };
    (!capped.is_empty()).then_some(capped)
}

/// Unicode general category Cf (format): the 170 code points of Unicode
/// 15.0 in the ranges below. `char::is_control` covers Cc only, and the
/// standard library exposes no category predicate; the set is small and
/// changes rarely enough to carry here rather than pull a crate in for one
/// call. Check it against `unicodedata` when the table's Unicode version
/// moves.
fn is_format(c: char) -> bool {
    const RANGES: &[(u32, u32)] = &[
        (0x00AD, 0x00AD),
        (0x0600, 0x0605),
        (0x061C, 0x061C),
        (0x06DD, 0x06DD),
        (0x070F, 0x070F),
        (0x0890, 0x0891),
        (0x08E2, 0x08E2),
        (0x180E, 0x180E),
        (0x200B, 0x200F),
        (0x202A, 0x202E),
        (0x2060, 0x2064),
        (0x2066, 0x206F),
        (0xFEFF, 0xFEFF),
        (0xFFF9, 0xFFFB),
        (0x110BD, 0x110BD),
        (0x110CD, 0x110CD),
        (0x13430, 0x1343F),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0001, 0xE0001),
        (0xE0020, 0xE007F),
    ];
    let cp = c as u32;
    RANGES.iter().any(|&(lo, hi)| (lo..=hi).contains(&cp))
}

/// Replace the token after any case-insensitive `Bearer` with `[redacted]`.
/// A well-behaved portal never echoes credentials, but a misconfigured
/// intercepting proxy or debug endpoint can reflect the request headers —
/// and this text goes straight to the operator's terminal (and scrollback).
///
/// A separator is any Unicode whitespace plus `=` and `:`, which covers the
/// shapes an echoed `Authorization` header actually arrives in: `Bearer tok`,
/// `Bearer=tok`, `Bearer:tok`, and the non-breaking space a proxy's
/// pretty-printer can substitute. Splitting on the ASCII space alone let
/// those last three through unredacted, which defeats the point of a function
/// that exists to keep credentials out of terminal scrollback. `Bearertoken`
/// is not a header and is left alone. Everything outside a replaced token is
/// preserved verbatim.
fn redact_bearer(s: &str) -> String {
    fn is_sep(c: char) -> bool {
        c.is_whitespace() || c == '=' || c == ':'
    }
    let width = |t: &str, keep: bool| -> usize {
        t.chars()
            .take_while(|c| is_sep(*c) == keep)
            .map(char::len_utf8)
            .sum()
    };

    // Byte ranges of the credentials to replace, found left to right.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut at = 0usize;
    while at < s.len() {
        let Some(kw) = s[at..].char_indices().map(|(i, _)| at + i).find(|&i| {
            s.get(i..i + 6)
                .is_some_and(|w| w.eq_ignore_ascii_case("bearer"))
                // Token-initial only: `nonbearer` is not the keyword.
                && s[..i].chars().next_back().map(is_sep).unwrap_or(true)
        }) else {
            break;
        };
        let after = kw + 6;
        let seps = width(&s[after..], true);
        if seps == 0 {
            // `Bearer` ends the text or runs into the next word — no
            // credential follows it.
            at = after;
            continue;
        }
        let start = after + seps;
        let token = width(&s[start..], false);
        if token > 0 {
            spans.push((start, start + token));
        }
        at = start + token;
    }

    let mut out = String::with_capacity(s.len());
    let mut prev = 0;
    for (start, end) in spans {
        out.push_str(&s[prev..start]);
        out.push_str("[redacted]");
        prev = end;
    }
    out.push_str(&s[prev..]);
    out
}

/// Replace any token shaped like a portal API key — `op_…` (operator) or
/// `vp_…` (vendor) — with `[redacted]`, whether or not a `Bearer` keyword
/// precedes it. A validation error that quotes the offending value, or a
/// reflected query parameter, would otherwise print the key itself. The
/// match is `\b(op|vp)_[A-Za-z0-9_-]+`: the prefix must start a word
/// (`stop_x` is not a key) and the key runs to the first character outside
/// the key alphabet, so surrounding punctuation is preserved.
fn redact_api_keys(s: &str) -> String {
    fn is_word(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '_'
    }
    fn is_key_char(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '_' || c == '-'
    }
    let mut out = String::with_capacity(s.len());
    let mut prev: Option<char> = None;
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let at_word_start = match prev {
            None => true,
            Some(p) => !is_word(p),
        };
        if at_word_start && (rest.starts_with("op_") || rest.starts_with("vp_")) {
            let key_len: usize = rest
                .chars()
                .take_while(|c| is_key_char(*c))
                .map(char::len_utf8)
                .sum();
            // `op_` alone, with nothing after the underscore, is not a key.
            if key_len > 3 {
                out.push_str("[redacted]");
                prev = rest[..key_len].chars().next_back();
                rest = &rest[key_len..];
                continue;
            }
        }
        out.push(c);
        prev = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salvage_message_shapes() {
        assert_eq!(
            salvage_message(r#"{"error":{"message":"no mesh mapping for kid"}}"#).as_deref(),
            Some("no mesh mapping for kid")
        );
        assert_eq!(
            salvage_message(r#"{"error":"quota exhausted"}"#).as_deref(),
            Some("quota exhausted")
        );
        assert_eq!(
            salvage_message(r#"{"message":"bad handle"}"#).as_deref(),
            Some("bad handle")
        );
        assert_eq!(
            salvage_message("plain refusal text").as_deref(),
            Some("plain refusal text")
        );
        // The portal's own refusals are RFC 7807 problem JSON; `detail` is the
        // line a person reads (found by the e2e goat suite: the portal named the
        // missing org and goat printed only the status).
        assert_eq!(
            salvage_message(r#"{"type":"urn:goat:portal:problem:notfound","title":"Not Found","status":404,"detail":"no org with prefix \"nope\""}"#).as_deref(),
            Some(r#"no org with prefix "nope""#)
        );
        // HTML, whitespace, and message-less JSON salvage nothing — the
        // caller falls back to the bare status rather than dumping noise.
        assert_eq!(salvage_message("<html><body>502</body></html>"), None);
        assert_eq!(salvage_message("   "), None);
        assert_eq!(salvage_message(r#"{"code":42}"#), None);
    }

    #[test]
    fn salvage_message_sanitizes_for_terminal() {
        // Control characters (incl. the ANSI escape byte) collapse to spaces.
        let m = salvage_message("bad\u{1b}[31mred\u{1b}[0m\nline").unwrap();
        assert!(!m.chars().any(|c| c.is_control()), "{m:?}");
        // An echoed bearer credential is redacted before terminal display.
        let m = salvage_message("auth Bearer vp_supersecret rejected").unwrap();
        assert!(!m.contains("vp_supersecret"), "{m}");
        assert!(m.contains("[redacted]"), "{m}");
        // JSON-derived messages are capped like every other path.
        let long = format!(r#"{{"message":"{}"}}"#, "x".repeat(1000));
        let m = salvage_message(&long).unwrap();
        assert!(m.chars().count() <= 401, "len {}", m.chars().count());
    }

    /// Format characters are not control characters, but a bidi override
    /// reorders what the operator reads, a zero-width joiner hides a split,
    /// and a tag character carries invisible text. None may reach the
    /// terminal; the visible text around them is kept.
    #[test]
    fn salvage_message_strips_format_characters() {
        let body = "grant \u{202e}desufer\u{202c} for op\u{200d}erator \u{feff}x\u{e0041}\u{ad}y";
        let m = salvage_message(body).unwrap();
        for bad in [
            '\u{202e}',
            '\u{202c}',
            '\u{200d}',
            '\u{feff}',
            '\u{e0041}',
            '\u{ad}',
        ] {
            assert!(!m.contains(bad), "{m:?} still carries U+{:04X}", bad as u32);
        }
        assert!(
            m.contains("grant") && m.contains("desufer") && m.contains("erator"),
            "{m:?}"
        );

        // Letters, marks, spacing, and symbols are untouched: the predicate
        // is the format category, not "anything unusual".
        let kept = "Forțele Aeriene Române\u{0301} café — 100 % ok";
        assert_eq!(salvage_message(kept).as_deref(), Some(kept));

        // The predicate is the category, not a guess at what looks odd.
        for (c, want) in [
            ('\u{202e}', true),
            ('\u{e0041}', true),
            ('\u{fff9}', true),
            ('\u{ad}', true),
            ('A', false),
            ('\u{a0}', false),
            ('\u{301}', false),
            ('\u{fffc}', false),
        ] {
            assert_eq!(is_format(c), want, "U+{:04X}", c as u32);
        }
    }

    /// The error body is read up to the cap and no further: a server or a
    /// proxy that answers a refusal with a huge body cannot make the client
    /// buffer all of it for a message that keeps 400 characters. A short
    /// body arrives whole, and the capped read still salvages the message.
    #[tokio::test]
    async fn read_capped_stops_at_the_cap() {
        let big = "y".repeat(3 * 1024);
        let resp = reqwest::Response::from(
            http::Response::builder()
                .status(500)
                .body(big.clone())
                .unwrap(),
        );
        assert_eq!(
            read_capped(resp, 1024).await.as_deref(),
            Some(&big.as_bytes()[..1024])
        );

        let resp = reqwest::Response::from(
            http::Response::builder()
                .status(500)
                .body("short".to_string())
                .unwrap(),
        );
        assert_eq!(
            read_capped(resp, 1024).await.as_deref(),
            Some(b"short".as_slice())
        );

        let resp =
            reqwest::Response::from(http::Response::builder().status(500).body(big).unwrap());
        let err = non_2xx(resp).await;
        assert_eq!(
            err.http_status(),
            Some(reqwest::StatusCode::INTERNAL_SERVER_ERROR)
        );
        assert!(err
            .server_message()
            .is_some_and(|m| m.chars().count() <= 401));
    }

    /// Every separator an echoed `Authorization` header realistically uses,
    /// not just the ASCII space. Each of these leaked the credential before.
    #[test]
    fn redact_bearer_covers_the_separators_headers_actually_use() {
        for input in [
            "auth Bearer vp_supersecret rejected",
            "auth bearer vp_supersecret rejected",
            "auth Bearer=vp_supersecret rejected",
            "auth Bearer:vp_supersecret rejected",
            "auth Bearer\u{00a0}vp_supersecret rejected",
            "auth Bearer  vp_supersecret rejected",
            "Bearer vp_supersecret",
        ] {
            let out = redact_bearer(input);
            assert!(!out.contains("vp_supersecret"), "{input:?} -> {out:?}");
            assert!(out.contains("[redacted]"), "{input:?} -> {out:?}");
        }

        // Text without a credential is returned unchanged — including the
        // shapes that only look like the keyword.
        for input in [
            "no credential here",
            "nonbearer vp_notatoken",
            "Bearertoken vp_notatoken",
            "trailing Bearer",
        ] {
            assert_eq!(redact_bearer(input), input, "{input:?}");
        }

        // Two echoed headers in one body: both go.
        let out = redact_bearer("Bearer aaa then Bearer bbb");
        assert_eq!(out, "Bearer [redacted] then Bearer [redacted]");
    }

    #[test]
    fn salvage_message_takes_a_json_string_root() {
        assert_eq!(
            salvage_message(r#""quota exceeded""#).as_deref(),
            Some("quota exceeded")
        );
        // Same sanitisation as every other shape: an empty or blank string
        // root salvages nothing, and a credential inside one is redacted.
        assert_eq!(salvage_message("\"\""), None);
        assert_eq!(salvage_message("\"   \""), None);
        assert_eq!(
            salvage_message(r#""bad key vp_abc123""#).as_deref(),
            Some("bad key [redacted]")
        );
    }

    /// An echoed key is redacted even with no `Bearer` keyword in front of
    /// it: a validation error that quotes the value, or a reflected query
    /// parameter, must not print the credential.
    #[test]
    fn redact_api_keys_covers_echoed_operator_and_vendor_keys() {
        for (input, want) in [
            ("key op_abc123 rejected", "key [redacted] rejected"),
            ("key vp_abc-123_x rejected", "key [redacted] rejected"),
            ("api_key=op_abc123", "api_key=[redacted]"),
            ("(vp_abc123)", "([redacted])"),
            ("op_abc123.", "[redacted]."),
            ("op_a vp_b", "[redacted] [redacted]"),
        ] {
            assert_eq!(redact_api_keys(input), want, "{input:?}");
        }
        // Shapes that only look like a key are left alone.
        for input in ["stop_x", "op_", "vp_ trailing", "OP_UPPER", "loop_vp_x"] {
            assert_eq!(redact_api_keys(input), input, "{input:?}");
        }
        // The salvage chain runs it after the bearer pass.
        let m = salvage_message(r#"{"error":"unknown key op_abc123"}"#).unwrap();
        assert_eq!(m, "unknown key [redacted]");
    }

    #[test]
    fn portal_error_status_and_message_accessors() {
        let bare = PortalError::status(reqwest::StatusCode::FORBIDDEN);
        let body = PortalError::HttpWithBody {
            status: reqwest::StatusCode::FORBIDDEN,
            code: Some("self_only".into()),
            message: "custodian mismatch".into(),
            path: "/api/machines/x".into(),
            retry_after: None,
        };
        assert_eq!(bare.http_status(), body.http_status());
        assert_eq!(bare.server_message(), None);
        assert_eq!(body.server_message(), Some("custodian mismatch"));
        assert_eq!(bare.error_code(), None);
        assert_eq!(body.error_code(), Some("self_only"));
        assert_eq!(PortalError::Transient("dns".into()).http_status(), None);
    }

    #[test]
    fn salvage_code_reads_the_onboard_envelope_code() {
        let env = r#"{"error":{"code":"operator_only","message":"no"}}"#;
        assert_eq!(salvage_code(env).as_deref(), Some("operator_only"));
        // No envelope, or a code that is not a plain identifier: nothing to match on.
        assert_eq!(salvage_code(r#"{"error":"no"}"#), None);
        assert_eq!(salvage_code("plain text"), None);
        assert_eq!(
            salvage_code(r#"{"error":{"code":"Self Only","message":"x"}}"#),
            None
        );
        assert_eq!(salvage_code(r#"{"error":{"code":"","message":"x"}}"#), None);
        assert_eq!(
            salvage_code(r#"{"error":{"code":"a[31m","message":"x"}}"#),
            None
        );
    }
}
