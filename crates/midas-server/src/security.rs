use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use midas_core::auth::{sign_session, verify_session};
use rand::RngCore;
use rand::rngs::OsRng;
use subtle::ConstantTimeEq;

use crate::state::AppState;

/// Per-request CSRF token inserted into request extensions by `csrf_middleware`.
#[derive(Clone, Debug)]
pub struct CsrfToken(pub String);

pub const SESSION_COOKIE: &str = "midas_session";
pub const CSRF_COOKIE: &str = "_csrf";
pub const CSRF_HEADER: &str = "x-csrf-token";
pub const REPORTE_TOKEN_HEADER: &str = "x-reporte-token";
pub const SYNC_TOKEN_HEADER: &str = "x-sync-token";

/// Extract a cookie value from the `Cookie` header.
pub fn get_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let mut it = part.trim().splitn(2, '=');
        let k = it.next()?.trim();
        let v = it.next()?.trim();
        if k == name {
            return Some(v.to_string());
        }
    }
    None
}

/// Generate a random 32-char hex CSRF token.
pub fn generate_csrf_token() -> String {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

/// Build a `Set-Cookie` header value for the signed session cookie.
pub fn session_set_cookie(state: &AppState, user_id: i64, session_version: i64) -> Option<String> {
    let token = sign_session(
        &state.session_secret,
        user_id,
        session_version,
        state.config.session_ttl_secs,
    )
    .ok()?;
    let secure = if state.config.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    Some(format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
        state.config.session_ttl_secs
    ))
}

/// Build a `Set-Cookie` header value that clears the session cookie.
pub fn clear_session_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

/// Build a `Set-Cookie` header value for the CSRF double-submit cookie.
pub fn csrf_set_cookie(token: &str, secure: bool) -> String {
    let sec = if secure { "; Secure" } else { "" };
    format!("{CSRF_COOKIE}={token}; Path=/; SameSite=Lax; Max-Age=604800{sec}")
}

/// Resolve the authenticated user ID from the signed session cookie, verifying `session_version`.
pub fn current_user_id(state: &AppState, headers: &HeaderMap) -> Option<i64> {
    let tok = get_cookie(headers, SESSION_COOKIE)?;
    let claims = verify_session(&state.session_secret, &tok).ok()?;
    let conn = state.conn.lock().ok()?;
    let db_ver: i64 = conn
        .query_row(
            "SELECT session_version FROM usuarios WHERE id = ?1",
            [claims.user_id],
            |r| r.get(0),
        )
        .ok()?;
    if db_ver != claims.session_version {
        return None;
    }
    Some(claims.user_id)
}

/// Check if the request carries a valid `X-Reporte-Token` header for `/api/reporte-ia*`.
pub fn has_valid_reporte_token(state: &AppState, headers: &HeaderMap) -> bool {
    let provided = match headers
        .get(REPORTE_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
    {
        Some(t) if !t.trim().is_empty() => t.trim(),
        _ => return false,
    };
    let expected = state
        .get_setting("reporte_ia_token")
        .or_else(|| std::env::var("MIDAS_REPORTE_TOKEN").ok())
        .or_else(|| std::env::var("REPORTE_IA_TOKEN").ok());
    let Some(exp) = expected.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    bool::from(provided.as_bytes().ct_eq(exp.trim().as_bytes()))
}

/// Check if the request carries a valid `X-Sync-Token` header for `/api/sync/*`.
pub fn has_valid_sync_token(state: &AppState, headers: &HeaderMap) -> bool {
    let provided = match headers.get(SYNC_TOKEN_HEADER).and_then(|v| v.to_str().ok()) {
        Some(t) if !t.trim().is_empty() => t.trim(),
        _ => return false,
    };
    let expected = state
        .get_setting("sync_token")
        .or_else(|| std::env::var("MIDAS_SYNC_TOKEN").ok());
    let Some(exp) = expected.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    bool::from(provided.as_bytes().ct_eq(exp.trim().as_bytes()))
}

/// Strict security headers middleware (CSP without `'unsafe-inline'` in `script-src`).
pub async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(
        header::HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
        ),
    );
    h.insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    h.insert(
        header::HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("geolocation=(), camera=(), microphone=(self)"),
    );
    resp
}

/// Enforce `ALLOWED_HOSTS` and `TRUSTED_ORIGINS` when configured.
pub async fn host_origin_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if !state.allowed_hosts.is_empty()
        && let Some(host) = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
    {
        let bare = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
        if !state.allowed_hosts.iter().any(|h| h == &bare || h == host) {
            return (StatusCode::BAD_REQUEST, "Invalid Host header").into_response();
        }
    }

    if !state.trusted_origins.is_empty()
        && is_mutating(req.method())
        && let Some(origin) = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
    {
        let origin_lc = origin.to_ascii_lowercase();
        if !state.trusted_origins.iter().any(|o| o == &origin_lc) {
            return (StatusCode::FORBIDDEN, "Untrusted Origin").into_response();
        }
    }

    next.run(req).await
}

/// Optional HTTP Basic auth middleware when `ENABLE_AUTH=true`.
pub async fn optional_basic_auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if !state.config.enable_auth {
        return next.run(req).await;
    }
    let path = req.uri().path();
    if path == "/salud" || path.starts_with("/static/") || path.starts_with("/api/reporte-ia") {
        return next.run(req).await;
    }

    let expected_user = std::env::var("MIDAS_BASIC_USER")
        .or_else(|_| std::env::var("AUTH_USER"))
        .unwrap_or_else(|_| "admin".to_string());
    let expected_pass = std::env::var("MIDAS_BASIC_PASS")
        .or_else(|_| std::env::var("AUTH_PASSWORD"))
        .unwrap_or_default();

    if expected_pass.is_empty() {
        return next.run(req).await;
    }

    let authorized = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Basic "))
        .and_then(|b64| BASE64.decode(b64).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|creds| {
            creds
                .split_once(':')
                .map(|(u, p)| (u.to_string(), p.to_string()))
        })
        .map(|(u, p)| {
            bool::from(u.as_bytes().ct_eq(expected_user.as_bytes()))
                && bool::from(p.as_bytes().ct_eq(expected_pass.as_bytes()))
        })
        .unwrap_or(false);

    if !authorized {
        let mut resp = (StatusCode::UNAUTHORIZED, "Authentication required").into_response();
        resp.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"Midas\""),
        );
        return resp;
    }
    next.run(req).await
}

/// Global CSRF double-submit cookie middleware (`_csrf` cookie + `X-CSRF-Token` header or `_csrf` form field).
///
/// Bypass is permitted **only** for `/api/reporte-ia*` requests with a valid `X-Reporte-Token`.
pub async fn csrf_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().clone();

    let is_reporte_api = path.starts_with("/api/reporte-ia");
    if is_reporte_api && has_valid_reporte_token(&state, req.headers()) {
        return next.run(req).await;
    }

    let is_sync_api = path.starts_with("/api/sync/");
    if is_sync_api && has_valid_sync_token(&state, req.headers()) {
        return next.run(req).await;
    }

    let cookie_tok = get_cookie(req.headers(), CSRF_COOKIE);

    if !is_mutating(&method) || path == "/salud" {
        let needs_cookie = cookie_tok.is_none();
        let token = cookie_tok.unwrap_or_else(generate_csrf_token);
        req.extensions_mut().insert(CsrfToken(token.clone()));
        let mut resp = next.run(req).await;
        if needs_cookie
            && let Ok(hv) =
                HeaderValue::from_str(&csrf_set_cookie(&token, state.config.cookie_secure))
        {
            resp.headers_mut().append(header::SET_COOKIE, hv);
        }
        return resp;
    }

    // Mutating request: validate CSRF token against `_csrf` cookie.
    let Some(expected) = cookie_tok else {
        return (StatusCode::FORBIDDEN, "Missing CSRF cookie").into_response();
    };

    if let Some(hdr) = req.headers().get(CSRF_HEADER).and_then(|v| v.to_str().ok())
        && bool::from(hdr.as_bytes().ct_eq(expected.as_bytes()))
    {
        req.extensions_mut().insert(CsrfToken(expected));
        return next.run(req).await;
    }

    // Also accept `_csrf` or `csrf_token` field in application/x-www-form-urlencoded body.
    let ct = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.starts_with("application/x-www-form-urlencoded") {
        let (parts, body) = req.into_parts();
        let bytes = match axum::body::to_bytes(body, 2 * 1024 * 1024).await {
            Ok(b) => b,
            Err(_) => return (StatusCode::BAD_REQUEST, "Body too large").into_response(),
        };
        let body_str = String::from_utf8_lossy(&bytes);
        let form_tok = body_str.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            if k == "_csrf" || k == "csrf_token" {
                Some(
                    percent_encoding::percent_decode_str(v)
                        .decode_utf8_lossy()
                        .into_owned(),
                )
            } else {
                None
            }
        });
        if let Some(t) = form_tok
            && bool::from(t.as_bytes().ct_eq(expected.as_bytes()))
        {
            let mut rebuilt = Request::from_parts(parts, Body::from(bytes));
            rebuilt.extensions_mut().insert(CsrfToken(expected));
            return next.run(rebuilt).await;
        }
    } else if ct.starts_with("multipart/form-data") {
        let boundary = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(extract_multipart_boundary);
        if let Some(boundary) = boundary {
            let (parts, body) = req.into_parts();
            let bytes = match axum::body::to_bytes(body, 16 * 1024 * 1024).await {
                Ok(b) => b,
                Err(_) => return (StatusCode::BAD_REQUEST, "Body too large").into_response(),
            };
            if let Some(t) = extract_multipart_csrf(&bytes, &boundary)
                && bool::from(t.as_bytes().ct_eq(expected.as_bytes()))
            {
                let mut rebuilt = Request::from_parts(parts, Body::from(bytes));
                rebuilt.extensions_mut().insert(CsrfToken(expected));
                return next.run(rebuilt).await;
            }
        }
    }

    (StatusCode::FORBIDDEN, "Invalid CSRF token").into_response()
}

fn extract_multipart_boundary(content_type: &str) -> Option<String> {
    for part in content_type.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed
            .strip_prefix("boundary=")
            .or_else(|| trimmed.strip_prefix("BOUNDARY="))
        {
            let b = val.trim().trim_matches('"');
            if !b.is_empty() {
                return Some(b.to_string());
            }
        }
    }
    None
}

fn extract_multipart_csrf(body: &[u8], boundary: &str) -> Option<String> {
    let delim = format!("--{boundary}");
    let body_str = String::from_utf8_lossy(body);
    for section in body_str.split(&delim) {
        if section.is_empty() || section == "--" || section == "--\r\n" || section == "--\n" {
            continue;
        }
        let (head, rest) = if let Some(pair) = section.split_once("\r\n\r\n") {
            pair
        } else if let Some(pair) = section.split_once("\n\n") {
            pair
        } else {
            continue;
        };
        let head_lc = head.to_ascii_lowercase();
        let is_csrf = head_lc.contains("name=\"csrf_token\"")
            || head_lc.contains("name=\"_csrf\"")
            || head_lc.contains("name=csrf_token")
            || head_lc.contains("name=_csrf");
        if is_csrf {
            let val = rest.trim_end_matches(&['\r', '\n'][..]).trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn is_mutating(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

/// Ensure a valid CSRF token string exists for rendering forms/meta tags.
/// Prefers the token injected into request extensions by `csrf_middleware` so the
/// rendered token always matches `Set-Cookie: _csrf`.
pub fn ensure_csrf_for_render(csrf_ext: Option<&CsrfToken>, headers: &HeaderMap) -> String {
    if let Some(CsrfToken(tok)) = csrf_ext {
        return tok.clone();
    }
    get_cookie(headers, CSRF_COOKIE).unwrap_or_else(generate_csrf_token)
}

/// Helper to redirect unauthenticated users to `/entrar`.
pub fn require_user(state: &AppState, headers: &HeaderMap) -> Result<i64, Response> {
    current_user_id(state, headers).ok_or_else(|| Redirect::to("/entrar").into_response())
}
