use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use midas_core::models::UserModules;
use minijinja::context;
use rusqlite::params;
use serde::Deserialize;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::{AppState, is_valid_theme};
use crate::templates::{load_user_context, render_page};

#[derive(Debug, Default, Deserialize)]
pub struct OnboardingForm {
    pub lang: Option<String>,
    pub tema: Option<String>,
    pub preset: Option<String>,
    pub custom_colors: Option<String>,
    pub budget_mode: Option<String>,
    pub mod_inversiones: Option<String>,
    pub mod_movimientos: Option<String>,
    pub mod_presupuestos: Option<String>,
    pub mod_recurrentes: Option<String>,
    pub mod_metas: Option<String>,
    pub mod_pasivos: Option<String>,
    pub mod_compartidos: Option<String>,
    pub mod_rebalanceo: Option<String>,
    pub mod_fiscalidad: Option<String>,
    pub mod_fire: Option<String>,
    pub mod_voz_ia: Option<String>,
}

fn is_checked(v: &Option<String>) -> bool {
    matches!(
        v.as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "on" | "yes")
    )
}

/// `GET /bienvenida` — 3 tabs: General/Tema/Idioma, Módulos (3 presets + 11 switches), Colores propios.
pub async fn onboarding_get(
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
        "bienvenida.html",
        "/bienvenida",
        user.as_ref(),
        &csrf,
        context! {
            tabs => vec!["general", "modulos", "colores"],
            presets => vec!["personal", "investments", "full"],
        },
    )
}

/// `POST /bienvenida`
pub async fn onboarding_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<OnboardingForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };

    let modules = if let Some(ref preset) = form.preset
        && let Some(m) = UserModules::from_preset(preset)
    {
        m
    } else {
        UserModules {
            inversiones: is_checked(&form.mod_inversiones),
            movimientos: is_checked(&form.mod_movimientos),
            presupuestos: is_checked(&form.mod_presupuestos),
            recurrentes: is_checked(&form.mod_recurrentes),
            metas: is_checked(&form.mod_metas),
            pasivos: is_checked(&form.mod_pasivos),
            compartidos: is_checked(&form.mod_compartidos),
            rebalanceo: is_checked(&form.mod_rebalanceo),
            fiscalidad: is_checked(&form.mod_fiscalidad),
            fire: is_checked(&form.mod_fire),
            voz_ia: is_checked(&form.mod_voz_ia),
        }
    };

    let modules_json = serde_json::to_string(&modules).unwrap_or_default();
    let lang = form
        .lang
        .as_deref()
        .filter(|l| matches!(*l, "es" | "en"))
        .unwrap_or("es");
    let tema = form
        .tema
        .as_deref()
        .filter(|t| is_valid_theme(t))
        .unwrap_or("midnight-blue");
    let budget_mode = form
        .budget_mode
        .as_deref()
        .filter(|b| matches!(*b, "limites" | "sobres"))
        .unwrap_or("limites");

    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let _ = conn.execute(
            "UPDATE usuarios
             SET lang = ?1, tema = ?2, visible_modules = ?3, custom_colors = ?4,
                 budget_mode = ?5, onboarding_done = 1
             WHERE id = ?6",
            params![
                lang,
                tema,
                modules_json,
                form.custom_colors.as_deref(),
                budget_mode,
                uid
            ],
        );
    }

    Redirect::to("/").into_response()
}
