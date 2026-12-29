use axum::http::{HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use midas_core::models::UserModules;
use minijinja::{Environment, UndefinedBehavior, Value, context};
use rust_decimal::Decimal;
use rust_embed::Embed;
use serde::Serialize;

use crate::i18n;
use crate::state::{AppState, THEMES};

/// Embedded static assets and MiniJinja templates from `../../assets`.
#[derive(Embed)]
#[folder = "../../assets"]
pub struct Assets;

#[derive(Debug, Clone, Serialize)]
pub struct UserContext {
    pub id: i64,
    pub nombre: String,
    pub name: String,
    pub has_password: bool,
    pub is_admin: bool,
    pub lang: String,
    pub tema: String,
    pub visible_modules: UserModules,
    pub custom_colors: Option<String>,
    pub budget_mode: String,
    pub onboarding_done: bool,
    pub privacy_hide_pct: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThemeInfo {
    pub id: &'static str,
    pub label: &'static str,
}

pub fn themes_list() -> Vec<ThemeInfo> {
    THEMES
        .iter()
        .map(|(id, label)| ThemeInfo { id, label })
        .collect()
}

/// Build a MiniJinja environment backed by `rust-embed` templates under `templates/`.
pub fn build_env(lang: &str) -> Environment<'static> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Lenient);
    let lang_owned = lang.to_string();

    env.set_loader(|name| {
        let key = format!("templates/{}", name.trim_start_matches('/'));
        if let Some(file) = Assets::get(&key) {
            let s = std::str::from_utf8(&file.data).ok().map(|v| v.to_string());
            return Ok(s);
        }
        Ok(None)
    });

    env.add_filter("dinero", |val: Value| -> String {
        let num = value_to_f64(&val);
        format_eur(num)
    });

    env.add_filter("pct", |val: Value| -> String {
        let num = value_to_f64(&val);
        format!("{num:+.2}%")
    });

    env.add_filter("avatar_initials", |val: Value| -> String {
        let s = val.as_str().unwrap_or_default();
        avatar_initials(s)
    });

    env.add_filter("avatar_hue", |val: Value| -> u32 {
        let s = val.as_str().unwrap_or_default();
        avatar_hue(s)
    });

    env.add_filter("subtype_label", |val: Value| -> String {
        let s = val.as_str().unwrap_or_default();
        subtype_label(s).to_string()
    });

    env.add_filter("t", move |key: String| -> String {
        i18n::t(&key, &lang_owned).to_string()
    });

    env.add_filter("tojson", |val: Value| -> String {
        serde_json::to_string(&val).unwrap_or_else(|_| "null".to_string())
    });

    env
}

/// Format a number in strict Spanish style: `45133.85` → `"45.133,85"`.
pub fn format_es_number(num: f64, decimals: usize) -> String {
    if !num.is_finite() {
        return format!(
            "0{}{}",
            if decimals > 0 { "," } else { "" },
            "0".repeat(decimals)
        );
    }
    let negative = num < 0.0;
    let abs_formatted = format!("{:.*}", decimals, num.abs());
    let (int_part, frac_part) = match abs_formatted.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (abs_formatted.as_str(), None),
    };
    let mut with_dots = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            with_dots.push('.');
        }
        with_dots.push(ch);
    }
    let int_es: String = with_dots.chars().rev().collect();
    let sign = if negative && int_es != "0"
        || (negative && frac_part.is_some_and(|f| f.chars().any(|c| c != '0')))
    {
        "-"
    } else {
        ""
    };
    match frac_part {
        Some(f) if decimals > 0 => format!("{sign}{int_es},{f}"),
        _ => format!("{sign}{int_es}"),
    }
}

/// Format a EUR currency amount in strict Spanish style: `45133.85` → `"45.133,85 €"`.
pub fn format_eur(num: f64) -> String {
    format!("{} €", format_es_number(num, 2))
}

/// Format a quantity cleanly in Spanish style without unnecessary trailing zeros.
pub fn format_qty(qty: f64) -> String {
    if !qty.is_finite() {
        return String::new();
    }
    let s = format!("{qty:.6}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    trimmed.replace('.', ",")
}

/// Return 2 uppercase initials from an asset name or ticker.
pub fn avatar_initials(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || c == '-' || c == '_' || c == '/')
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() >= 2 {
        let mut out = String::with_capacity(2);
        if let Some(c1) = words[0].chars().find(|c| c.is_alphanumeric()) {
            out.extend(c1.to_uppercase());
        }
        if let Some(c2) = words[1].chars().find(|c| c.is_alphanumeric()) {
            out.extend(c2.to_uppercase());
        }
        if !out.is_empty() {
            return out;
        }
    }
    let alnum: Vec<char> = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect();
    if alnum.is_empty() {
        "?".to_string()
    } else {
        alnum.into_iter().flat_map(|c| c.to_uppercase()).collect()
    }
}

/// Deterministic HSL hue (0..360) from string hash (FNV-1a 32-bit).
pub fn avatar_hue(s: &str) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    for b in s.to_lowercase().bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16_777_619);
    }
    hash % 360
}

/// Human-readable Spanish label for an asset subtype (with fallback for v1 asset_type).
pub fn subtype_label(subtype: &str) -> &'static str {
    match subtype.trim().to_ascii_lowercase().as_str() {
        "accion" | "stock" => "Acción",
        "etf" => "ETF",
        "fondo" | "fund" => "Fondo",
        "cripto" | "crypto" => "Cripto",
        "cuenta_bancaria" | "cash" => "Cuenta",
        "cuenta_remunerada" => "Cuenta remunerada",
        "renta_fija" | "bond" => "Renta fija",
        "plan_pensiones" => "Plan de pensiones",
        "inmueble_otro" | "real_estate" | "other" => "Inmueble / Otro",
        "pasivo_deuda" | "debt" => "Pasivo / Deuda",
        _ => "Otro",
    }
}

/// Convert `"YYYY-MM"` (or `"YYYY-MM-DD"`) to Spanish month label, e.g. `"Diciembre 2026"`.
pub fn month_label_es(date_str: &str) -> String {
    let ym = date_str.get(..7).unwrap_or(date_str);
    let mut parts = ym.split('-');
    let Some(year) = parts.next() else {
        return ym.to_string();
    };
    let Some(month) = parts.next() else {
        return ym.to_string();
    };
    let month_name = match month {
        "01" => "Enero",
        "02" => "Febrero",
        "03" => "Marzo",
        "04" => "Abril",
        "05" => "Mayo",
        "06" => "Junio",
        "07" => "Julio",
        "08" => "Agosto",
        "09" => "Septiembre",
        "10" => "Octubre",
        "11" => "Noviembre",
        "12" => "Diciembre",
        _ => return ym.to_string(),
    };
    format!("{month_name} {year}")
}

fn value_to_f64(val: &Value) -> f64 {
    if let Ok(s) = serde_json::to_string(val) {
        let trimmed = s.trim_matches('"');
        if let Ok(d) = trimmed.parse::<Decimal>() {
            return d.to_string().parse::<f64>().unwrap_or(0.0);
        }
        if let Ok(f) = trimmed.parse::<f64>() {
            return f;
        }
    }
    0.0
}

/// Load a user's template context from SQLite.
pub fn load_user_context(conn: &rusqlite::Connection, user_id: i64) -> Option<UserContext> {
    conn.query_row(
        "SELECT id, nombre, is_admin, lang, tema, visible_modules, custom_colors, budget_mode, onboarding_done, privacy_hide_pct, password_hash
         FROM usuarios WHERE id = ?1",
        [user_id],
        |r| {
            let nombre: String = r.get(1)?;
            let modules_raw: Option<String> = r.get(5)?;
            let modules = modules_raw
                .as_deref()
                .and_then(|s| serde_json::from_str::<UserModules>(s).ok())
                .unwrap_or_default();
            let password_hash: Option<String> = r.get(10)?;
            Ok(UserContext {
                id: r.get(0)?,
                name: nombre.clone(),
                nombre,
                has_password: password_hash.is_some_and(|s| !s.is_empty()),
                is_admin: r.get::<_, i64>(2)? != 0,
                lang: r.get::<_, Option<String>>(3)?.unwrap_or_else(|| "es".to_string()),
                tema: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "midnight-blue".to_string()),
                visible_modules: modules,
                custom_colors: r.get(6)?,
                budget_mode: r.get::<_, Option<String>>(7)?.unwrap_or_else(|| "limites".to_string()),
                onboarding_done: r.get::<_, i64>(8)? != 0,
                privacy_hide_pct: r.get::<_, i64>(9)? != 0,
            })
        },
    )
    .ok()
}

pub fn load_all_users(conn: &rusqlite::Connection) -> Vec<UserContext> {
    let mut out = Vec::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, nombre, is_admin, lang, tema, visible_modules, custom_colors, budget_mode, onboarding_done, privacy_hide_pct, password_hash
         FROM usuarios ORDER BY id ASC",
    ) else {
        return out;
    };
    let rows = stmt.query_map([], |r| {
        let nombre: String = r.get(1)?;
        let modules_raw: Option<String> = r.get(5)?;
        let modules = modules_raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<UserModules>(s).ok())
            .unwrap_or_default();
        let password_hash: Option<String> = r.get(10)?;
        Ok(UserContext {
            id: r.get(0)?,
            name: nombre.clone(),
            nombre,
            has_password: password_hash.is_some_and(|s| !s.is_empty()),
            is_admin: r.get::<_, i64>(2)? != 0,
            lang: r
                .get::<_, Option<String>>(3)?
                .unwrap_or_else(|| "es".to_string()),
            tema: r
                .get::<_, Option<String>>(4)?
                .unwrap_or_else(|| "midnight-blue".to_string()),
            visible_modules: modules,
            custom_colors: r.get(6)?,
            budget_mode: r
                .get::<_, Option<String>>(7)?
                .unwrap_or_else(|| "limites".to_string()),
            onboarding_done: r.get::<_, i64>(8)? != 0,
            privacy_hide_pct: r.get::<_, i64>(9)? != 0,
        })
    });
    if let Ok(iter) = rows {
        for item in iter.flatten() {
            out.push(item);
        }
    }
    out
}

/// Render a template with the standard global context. If the template is missing
/// or fails to render, returns a clean HTML fallback with HTTP 200 (or 500 on syntax error).
#[allow(clippy::too_many_arguments)]
pub fn render_page(
    state: &AppState,
    template_name: &str,
    path: &str,
    active_user: Option<&UserContext>,
    csrf_token: &str,
    extra: Value,
) -> Response {
    let lang = active_user
        .map(|u| u.lang.as_str())
        .unwrap_or(state.config.default_lang.as_str());
    let active_theme = active_user
        .map(|u| u.tema.as_str())
        .unwrap_or(state.config.default_theme.as_str());
    let modules = active_user
        .map(|u| u.visible_modules.clone())
        .unwrap_or_default();
    let all_users = state
        .conn
        .lock()
        .map(|c| load_all_users(&c))
        .unwrap_or_default();

    let env = build_env(lang);
    let active_nav = match path {
        "/" => "dashboard",
        p if p.starts_with("/activos") => "activos",
        p if p.starts_with("/operaciones") => "operaciones",
        p if p.starts_with("/transacciones") => "transacciones",
        p if p.starts_with("/presupuestos") => "presupuestos",
        p if p.starts_with("/metas") => "metas",
        p if p.starts_with("/recurrentes") => "recurrentes",
        p if p.starts_with("/calendario") => "calendario",
        p if p.starts_with("/compartidos") => "compartidos",
        p if p.starts_with("/analisis/rebalanceo") || p.starts_with("/rebalanceo") => "rebalanceo",
        p if p.starts_with("/analisis/fiscalidad") || p.starts_with("/fiscalidad") => "fiscalidad",
        p if p.starts_with("/analisis/fire") || p.starts_with("/fire") => "fire",
        p if p.starts_with("/analisis") => "analisis",
        p if p.starts_with("/ajustes") => "ajustes",
        _ => "",
    };

    let mut map = serde_json::Map::new();
    if let Ok(serde_json::Value::Object(extra_map)) = serde_json::to_value(&extra) {
        for (k, v) in extra_map {
            map.insert(k, v);
        }
    }
    map.insert(
        "active_user".to_string(),
        serde_json::to_value(active_user).unwrap_or(serde_json::Value::Null),
    );
    map.insert(
        "user".to_string(),
        serde_json::to_value(active_user).unwrap_or(serde_json::Value::Null),
    );
    map.insert(
        "all_users".to_string(),
        serde_json::to_value(&all_users).unwrap_or_default(),
    );
    map.insert(
        "users".to_string(),
        serde_json::to_value(&all_users).unwrap_or_default(),
    );
    map.insert(
        "modules".to_string(),
        serde_json::to_value(&modules).unwrap_or_default(),
    );
    map.insert(
        "active_theme".to_string(),
        serde_json::Value::String(active_theme.to_string()),
    );
    map.insert(
        "theme".to_string(),
        serde_json::Value::String(active_theme.to_string()),
    );
    map.insert(
        "themes".to_string(),
        serde_json::to_value(themes_list()).unwrap_or_default(),
    );
    map.insert(
        "csrf_token".to_string(),
        serde_json::Value::String(csrf_token.to_string()),
    );
    map.insert(
        "lang".to_string(),
        serde_json::Value::String(lang.to_string()),
    );
    map.insert(
        "path".to_string(),
        serde_json::Value::String(path.to_string()),
    );
    map.insert(
        "active_nav".to_string(),
        serde_json::Value::String(active_nav.to_string()),
    );
    map.insert(
        "base_currency".to_string(),
        serde_json::Value::String(state.config.base_currency.clone()),
    );
    map.insert(
        "demo_mode".to_string(),
        serde_json::Value::Bool(state.demo_mode),
    );
    map.insert(
        "data".to_string(),
        serde_json::to_value(&extra).unwrap_or(serde_json::Value::Null),
    );
    let globals = context! { ..Value::from_serialize(serde_json::Value::Object(map)) };

    match env.get_template(template_name) {
        Ok(tmpl) => match tmpl.render(globals) {
            Ok(html) => Html(html).into_response(),
            Err(e) => {
                tracing::error!(template = template_name, error = %e, "template render failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Html(format!(
                        "<!doctype html><html><body><h1>Render error</h1><pre>{}</pre></body></html>",
                        html_escape(&e.to_string())
                    )),
                )
                    .into_response()
            }
        },
        Err(_) => {
            // Minimal self-contained fallback when template is not yet embedded.
            let body = format!(
                "<!doctype html><html lang=\"{lang}\" data-theme=\"{active_theme}\"><head><meta charset=\"utf-8\"><meta name=\"csrf-token\" content=\"{csrf}\"><title>Midas</title></head><body><main data-path=\"{path}\"><h1>Midas v2.0</h1><p>Template <code>{tmpl}</code> not yet embedded.</p></main></body></html>",
                lang = html_escape(lang),
                active_theme = html_escape(active_theme),
                csrf = html_escape(csrf_token),
                path = html_escape(path),
                tmpl = html_escape(template_name),
            );
            Html(body).into_response()
        }
    }
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

/// Serve an embedded static file under `assets/static/...`.
pub fn serve_static(path: &str) -> Response {
    let clean = path.trim_start_matches('/');
    if clean.contains("..") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let key = format!("static/{clean}");
    match Assets::get(&key) {
        Some(file) => {
            let mime = mime_guess::from_path(clean).first_or_octet_stream();
            let mut resp = (StatusCode::OK, file.data.into_owned()).into_response();
            if let Ok(hv) = HeaderValue::from_str(mime.as_ref()) {
                resp.headers_mut()
                    .insert(axum::http::header::CONTENT_TYPE, hv);
            }
            resp.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            resp
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
