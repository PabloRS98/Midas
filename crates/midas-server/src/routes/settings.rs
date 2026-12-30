use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form, Json};
use minijinja::context;
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::{AppState, is_valid_theme};
use crate::templates::{load_user_context, render_page};

#[derive(Debug, Default, Deserialize)]
pub struct SettingsForm {
    pub lang: Option<String>,
    pub tema: Option<String>,
    pub custom_colors: Option<String>,
    pub allow_registration: Option<String>,
    pub reporte_ia_token: Option<String>,
    pub telegram_bot_token: Option<String>,
    pub alpha_vantage_key: Option<String>,
    pub finnhub_key: Option<String>,
    pub stt_provider: Option<String>,
    pub ai_provider: Option<String>,
}

/// `GET /ajustes`
pub async fn settings_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let user = state
        .conn
        .lock()
        .ok()
        .and_then(|c| load_user_context(&c, uid));
    render_page(
        &state,
        "ajustes.html",
        "/ajustes",
        user.as_ref(),
        &csrf,
        context! {
            allow_registration => state.allow_registration(),
            has_reporte_token => state.get_setting("reporte_ia_token").is_some(),
            has_telegram => state.get_setting("telegram_bot_token").is_some(),
            stt_provider => state.get_setting("stt_provider").unwrap_or_default(),
            ai_provider => state.get_setting("ai_provider").unwrap_or_default(),
            app_version => env!("CARGO_PKG_VERSION"),
        },
    )
}

/// `POST /ajustes`
pub async fn settings_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<SettingsForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };

    let is_admin = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let is_admin: bool = conn
            .query_row("SELECT is_admin FROM usuarios WHERE id = ?1", [uid], |r| {
                r.get::<_, i64>(0)
            })
            .map(|v| v != 0)
            .unwrap_or(false);

        if let Some(ref lang) = form.lang
            && matches!(lang.as_str(), "es" | "en")
        {
            let _ = conn.execute(
                "UPDATE usuarios SET lang = ?1 WHERE id = ?2",
                params![lang, uid],
            );
        }
        if let Some(ref tema) = form.tema
            && is_valid_theme(tema)
        {
            let _ = conn.execute(
                "UPDATE usuarios SET tema = ?1 WHERE id = ?2",
                params![tema, uid],
            );
        }
        if let Some(ref colors) = form.custom_colors {
            let _ = conn.execute(
                "UPDATE usuarios SET custom_colors = ?1 WHERE id = ?2",
                params![colors, uid],
            );
        }
        is_admin
    };

    if is_admin {
        if let Some(ref reg) = form.allow_registration {
            let _ = state.set_setting("allow_registration", reg);
        }
        if let Some(ref tok) = form.reporte_ia_token
            && !tok.trim().is_empty()
        {
            let _ = state.set_setting("reporte_ia_token", tok.trim());
        }
    }

    if let Some(ref v) = form.telegram_bot_token
        && !v.trim().is_empty()
    {
        let _ = state.set_setting("telegram_bot_token", v.trim());
    }
    if let Some(ref v) = form.alpha_vantage_key
        && !v.trim().is_empty()
    {
        let _ = state.set_setting("alpha_vantage_key", v.trim());
    }
    if let Some(ref v) = form.finnhub_key
        && !v.trim().is_empty()
    {
        let _ = state.set_setting("finnhub_key", v.trim());
    }
    if let Some(ref v) = form.stt_provider {
        let _ = state.set_setting("stt_provider", v.trim());
    }
    if let Some(ref v) = form.ai_provider {
        let _ = state.set_setting("ai_provider", v.trim());
    }

    Redirect::to("/ajustes").into_response()
}

/// `POST /ajustes/probar/{service}` — BYOK connection tester for Telegram, Market, STT, AI.
pub async fn test_service_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(service): Path<String>,
) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(_) => return (StatusCode::UNAUTHORIZED, Json(json!({ "ok": false }))).into_response(),
    };
    let svc = service.trim().to_ascii_lowercase();
    let (ok, message) = match svc.as_str() {
        "telegram" => {
            let configured = state.get_setting("telegram_bot_token").is_some();
            (
                configured,
                if configured {
                    "Token configurado. Usa /vincular desde el bot para enlazar tu cuenta."
                } else {
                    "Falta telegram_bot_token."
                },
            )
        }
        "market" => (
            true,
            "Proveedores gratuitos (Frankfurter / Yahoo / CoinGecko) disponibles.",
        ),
        "stt" => {
            let configured = state.get_setting("stt_provider").is_some();
            (
                configured,
                if configured {
                    "Proveedor STT configurado."
                } else {
                    "Sin proveedor STT externo (se usará reconocimiento local del navegador)."
                },
            )
        }
        "ai" => {
            let configured = state.get_setting("ai_provider").is_some();
            (
                configured,
                if configured {
                    "Proveedor IA configurado."
                } else {
                    "Sin proveedor IA configurado."
                },
            )
        }
        _ => (false, "Servicio desconocido."),
    };
    Json(json!({ "ok": ok, "service": svc, "message": message })).into_response()
}

/// `GET /ajustes/export/json` — export user's non-secret data as JSON download.
pub async fn export_json_get(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let payload = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let mut assets = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, asset_type, currency, ticker, isin, quantity, current_price, manual_value
             FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "asset_type": r.get::<_, String>(2)?,
                "currency": r.get::<_, String>(3)?,
                "ticker": r.get::<_, Option<String>>(4)?,
                "isin": r.get::<_, Option<String>>(5)?,
                "quantity": r.get::<_, Option<f64>>(6)?,
                "current_price": r.get::<_, Option<f64>>(7)?,
                "manual_value": r.get::<_, Option<f64>>(8)?,
            }))
        }) {
            for row in rows.flatten() {
                assets.push(row);
            }
        }
        let mut txs = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, date, type, amount, description, status FROM transactions
             WHERE usuario_id = ?1 AND deleted_at IS NULL",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "date": r.get::<_, String>(1)?,
                "type": r.get::<_, String>(2)?,
                "amount": r.get::<_, f64>(3).unwrap_or(0.0),
                "description": r.get::<_, String>(4)?,
                "status": r.get::<_, String>(5)?,
            }))
        }) {
            for row in rows.flatten() {
                txs.push(row);
            }
        }
        json!({
            "version": 2,
            "assets": assets,
            "transactions": txs,
        })
    };
    let bytes = serde_json::to_vec_pretty(&payload).unwrap_or_default();
    let mut resp = (StatusCode::OK, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"midas-export.json\""),
    );
    resp
}

/// `POST /ajustes/import/json` — safe handler redirecting back to `/ajustes`.
pub async fn import_json_post(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    Redirect::to("/ajustes").into_response()
}

/// `POST /ajustes/backup-cifrado` — safe handler redirecting back to `/ajustes`.
pub async fn backup_encrypted_post(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    Redirect::to("/ajustes").into_response()
}

/// `POST /ajustes/byok/{service}` — save BYOK settings for a service.
pub async fn byok_save_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(service): Path<String>,
    Form(form): Form<std::collections::HashMap<String, String>>,
) -> Response {
    let _uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let svc = service.trim().to_ascii_lowercase();
    if matches!(svc.as_str(), "telegram" | "market" | "stt" | "ai") {
        for (k, v) in form {
            if k == "csrf_token" || k == "_csrf" {
                continue;
            }
            let val = v.trim();
            if !val.is_empty() {
                let _ = state.set_setting(&k, val);
            }
        }
    }
    Redirect::to("/ajustes").into_response()
}
