use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use midas_core::auth::{hash_password_argon2id, needs_rehash, verify_password};
use midas_core::demo::seed_demo_dataset;
use midas_core::models::UserModules;
use minijinja::context;
use rusqlite::params;
use serde::Deserialize;

use crate::security::{
    CsrfToken, clear_session_cookie, ensure_csrf_for_render, require_user, session_set_cookie,
};
use crate::state::AppState;
use crate::templates::render_page;

#[derive(Debug, Deserialize)]
pub struct LoginForm {
    #[serde(default)]
    pub user_id: Option<i64>,
    #[serde(default)]
    pub nombre: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateUserForm {
    #[serde(default)]
    pub nombre: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct PasswordForm {
    #[serde(default)]
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Deserialize)]
pub struct RenameForm {
    pub nombre: String,
}

/// `GET /entrar`
pub async fn login_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let allow_registration = state.allow_registration();
    render_page(
        &state,
        "entrar.html",
        "/entrar",
        None,
        &csrf,
        context! {
            allow_registration => allow_registration,
            error => None::<String>,
        },
    )
}

/// `POST /entrar` — authenticates user, enforces rate limit, rehashes legacy PBKDF2 → Argon2id.
pub async fn login_post(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let raw_name = form
        .nombre
        .as_deref()
        .or(form.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let key = if let Some(uid) = form.user_id {
        format!("id:{uid}")
    } else {
        raw_name.unwrap_or_default().to_ascii_lowercase()
    };

    if let Err(e) = state.rate_limiter.check(&key) {
        let mut resp = render_page(
            &state,
            "entrar.html",
            "/entrar",
            None,
            &csrf,
            context! {
                allow_registration => state.allow_registration(),
                error => format!("{e}"),
            },
        );
        *resp.status_mut() = StatusCode::TOO_MANY_REQUESTS;
        return resp;
    }

    let lookup = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        if let Some(uid) = form.user_id {
            conn.query_row(
                "SELECT id, password_hash, session_version, onboarding_done FROM usuarios WHERE id = ?1",
                [uid],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)? != 0,
                    ))
                },
            )
            .ok()
        } else if let Some(name) = raw_name {
            conn.query_row(
                "SELECT id, password_hash, session_version, onboarding_done FROM usuarios WHERE LOWER(nombre) = LOWER(?1)",
                [name],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)? != 0,
                    ))
                },
            )
            .ok()
        } else {
            None
        }
    };

    let Some((user_id, stored_hash_opt, session_version, onboarding_done)) = lookup else {
        state.rate_limiter.record_failure(&key);
        let mut resp = render_page(
            &state,
            "entrar.html",
            "/entrar",
            None,
            &csrf,
            context! {
                allow_registration => state.allow_registration(),
                error => "Credenciales inválidas",
            },
        );
        *resp.status_mut() = StatusCode::UNAUTHORIZED;
        return resp;
    };

    if let Some(ref stored_hash) = stored_hash_opt
        && !stored_hash.is_empty()
    {
        let ok = verify_password(&form.password, stored_hash).unwrap_or(false);
        if !ok {
            state.rate_limiter.record_failure(&key);
            let mut resp = render_page(
                &state,
                "entrar.html",
                "/entrar",
                None,
                &csrf,
                context! {
                    allow_registration => state.allow_registration(),
                    error => "Credenciales inválidas",
                },
            );
            *resp.status_mut() = StatusCode::UNAUTHORIZED;
            return resp;
        }

        // Automatic PBKDF2 → Argon2id rehash on successful login.
        if needs_rehash(stored_hash)
            && let Ok(new_hash) = hash_password_argon2id(&form.password)
        {
            let conn = state.conn.lock().expect("db mutex poisoned");
            let _ = conn.execute(
                "UPDATE usuarios SET password_hash = ?1 WHERE id = ?2",
                params![new_hash, user_id],
            );
        }
    }

    state.rate_limiter.reset(&key);
    let target = if onboarding_done { "/" } else { "/bienvenida" };
    let mut resp = Redirect::to(target).into_response();
    if let Some(cookie) = session_set_cookie(&state, user_id, session_version)
        && let Ok(hv) = HeaderValue::from_str(&cookie)
    {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

/// `POST /salir`
pub async fn logout_post() -> Response {
    let mut resp = Redirect::to("/entrar").into_response();
    if let Ok(hv) = HeaderValue::from_str(&clear_session_cookie()) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

/// `POST /usuarios` and `POST /registro` — register new user respecting `allow_registration`.
pub async fn create_user_post(
    State(state): State<AppState>,
    Form(form): Form<CreateUserForm>,
) -> Response {
    let nombre = form
        .nombre
        .as_deref()
        .or(form.name.as_deref())
        .unwrap_or("")
        .trim();
    if nombre.is_empty() || nombre.len() > 40 {
        return (StatusCode::BAD_REQUEST, "Nombre de usuario inválido").into_response();
    }

    if !state.allow_registration() {
        return (StatusCode::FORBIDDEN, "Registro deshabilitado").into_response();
    }

    let password_hash = if form.password.is_empty() {
        None
    } else {
        match hash_password_argon2id(&form.password) {
            Ok(h) => Some(h),
            Err(e) => return (StatusCode::BAD_REQUEST, format!("{e}")).into_response(),
        }
    };

    let (user_id, session_version) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let existing_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM usuarios", [], |r| r.get(0))
            .unwrap_or(0);
        let is_admin = if existing_count == 0 { 1 } else { 0 };
        let modules_json = serde_json::to_string(&UserModules::full()).unwrap_or_default();

        match conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, visible_modules, session_version, onboarding_done, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, 0, CURRENT_TIMESTAMP)",
            params![nombre, password_hash, is_admin, modules_json],
        ) {
            Ok(_) => (conn.last_insert_rowid(), 1i64),
            Err(_) => return (StatusCode::CONFLICT, "Usuario ya existe").into_response(),
        }
    };

    let mut resp = Redirect::to("/bienvenida").into_response();
    if let Some(cookie) = session_set_cookie(&state, user_id, session_version)
        && let Ok(hv) = HeaderValue::from_str(&cookie)
    {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

/// `POST /usuarios/password` — updates password with Argon2id and increments `session_version`.
pub async fn change_password_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<PasswordForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };

    let new_hash = match hash_password_argon2id(&form.new_password) {
        Ok(h) => h,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e}")).into_response(),
    };

    let new_version = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let current_hash: Option<String> = conn
            .query_row(
                "SELECT password_hash FROM usuarios WHERE id = ?1",
                [uid],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        if let Some(ref cur) = current_hash
            && !cur.is_empty()
            && !verify_password(&form.current_password, cur).unwrap_or(false)
        {
            return (StatusCode::FORBIDDEN, "Contraseña actual incorrecta").into_response();
        }
        let _ = conn.execute(
            "UPDATE usuarios SET password_hash = ?1, session_version = session_version + 1 WHERE id = ?2",
            params![new_hash, uid],
        );
        conn.query_row(
            "SELECT session_version FROM usuarios WHERE id = ?1",
            [uid],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(1)
    };

    let mut resp = Redirect::to("/ajustes").into_response();
    if let Some(cookie) = session_set_cookie(&state, uid, new_version)
        && let Ok(hv) = HeaderValue::from_str(&cookie)
    {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

/// `POST /usuarios/renombrar`
pub async fn rename_user_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<RenameForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let nombre = form.nombre.trim();
    if nombre.is_empty() || nombre.len() > 40 {
        return (StatusCode::BAD_REQUEST, "Nombre inválido").into_response();
    }
    let conn = state.conn.lock().expect("db mutex poisoned");
    match conn.execute(
        "UPDATE usuarios SET nombre = ?1 WHERE id = ?2",
        params![nombre, uid],
    ) {
        Ok(_) => Redirect::to("/ajustes").into_response(),
        Err(_) => (StatusCode::CONFLICT, "Nombre ya en uso").into_response(),
    }
}

/// `POST /demo` — seeds fictional demo dataset if needed and signs in.
pub async fn demo_post(State(state): State<AppState>) -> Response {
    let (uid, session_version) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let uid = match seed_demo_dataset(&conn) {
            Ok(id) => id,
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
        };
        let ver: i64 = conn
            .query_row(
                "SELECT session_version FROM usuarios WHERE id = ?1",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(1);
        (uid, ver)
    };

    let mut resp = Redirect::to("/").into_response();
    if let Some(cookie) = session_set_cookie(&state, uid, session_version)
        && let Ok(hv) = HeaderValue::from_str(&cookie)
    {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}
