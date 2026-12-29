use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use midas_core::auth::hash_password_argon2id;
use midas_core::config::AppConfig;
use midas_core::db::open_in_memory;
use midas_core::migrations::migrate;
use midas_core::models::UserModules;
use midas_server::build_router;
use midas_server::state::AppState;
use rusqlite::params;
use tempfile::tempdir;
use tower::ServiceExt;

fn setup_app() -> (axum::Router, AppState, tempfile::TempDir) {
    let dir = tempdir().unwrap();
    let mut conn = open_in_memory().unwrap();
    migrate(&mut conn, None).unwrap();

    let cfg = AppConfig {
        db_path: dir.path().join("midas.db"),
        backups_dir: dir.path().join("backups"),
        attachments_dir: dir.path().join("attachments"),
        ..AppConfig::default()
    };
    let state = AppState::new(conn, cfg).unwrap();
    let router = build_router(state.clone());
    (router, state, dir)
}

fn extract_cookie(resp: &axum::response::Response, name: &str) -> Option<String> {
    for val in resp.headers().get_all(header::SET_COOKIE) {
        if let Ok(s) = val.to_str()
            && let Some(first) = s.split(';').next()
            && let Some((k, v)) = first.split_once('=')
            && k.trim() == name
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

async fn login_with_csrf(app: &axum::Router, username: &str, password: &str) -> (String, String) {
    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/entrar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let csrf = extract_cookie(&get_resp, "_csrf").expect("GET /entrar must set _csrf cookie");

    let form_body = format!("nombre={username}&password={password}");
    let post_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/entrar")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::COOKIE, format!("_csrf={csrf}"))
                .header("X-CSRF-Token", &csrf)
                .body(Body::from(form_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_resp.status(), StatusCode::SEE_OTHER);
    let session =
        extract_cookie(&post_resp, "midas_session").expect("POST /entrar must set midas_session");
    (session, csrf)
}

#[tokio::test]
async fn salud_returns_200_and_strict_csp() {
    let (app, _state, _dir) = setup_app();
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/salud")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let csp = resp
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("script-src 'self'"));
    assert!(!csp.contains("script-src 'self' 'unsafe-inline'"));

    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["status"], "ok");
}

#[tokio::test]
async fn auth_login_session_and_csrf_protection() {
    let (app, state, _dir) = setup_app();
    let pw_hash = hash_password_argon2id("secret123").unwrap();
    {
        let conn = state.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('alice', ?1, 1, 1, 1)",
            [pw_hash],
        )
        .unwrap();
    }

    // Mutating request without CSRF must be rejected with 403.
    let no_csrf = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/entrar")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("nombre=alice&password=secret123"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_csrf.status(), StatusCode::FORBIDDEN);

    let (session, _csrf) = login_with_csrf(&app, "alice", "secret123").await;
    let dash = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/")
                .header(header::COOKIE, format!("midas_session={session}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dash.status(), StatusCode::OK);
}

#[tokio::test]
async fn bienvenida_module_toggles_persist() {
    let (app, state, _dir) = setup_app();
    let pw_hash = hash_password_argon2id("pw").unwrap();
    {
        let conn = state.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('bob', ?1, 1, 0, 1)",
            [pw_hash],
        )
        .unwrap();
    }

    let (session, csrf) = login_with_csrf(&app, "bob", "pw").await;
    let body = "lang=en&tema=nordic-slate&mod_inversiones=1&mod_rebalanceo=1&mod_fiscalidad=1";
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/bienvenida")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(
                    header::COOKIE,
                    format!("midas_session={session}; _csrf={csrf}"),
                )
                .header("X-CSRF-Token", &csrf)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);

    let (lang, tema, mods_json): (String, String, String) = {
        let conn = state.conn.lock().unwrap();
        conn.query_row(
            "SELECT lang, tema, visible_modules FROM usuarios WHERE nombre = 'bob'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    assert_eq!(lang, "en");
    assert_eq!(tema, "nordic-slate");
    let mods: UserModules = serde_json::from_str(&mods_json).unwrap();
    assert!(mods.inversiones && mods.rebalanceo && mods.fiscalidad);
    assert!(!mods.movimientos && !mods.presupuestos && !mods.compartidos);
}

#[tokio::test]
async fn reporte_ia_requires_valid_token() {
    let (app, state, _dir) = setup_app();
    state
        .set_setting("reporte_ia_token", "tok-test-98765")
        .unwrap();

    let missing = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/reporte-ia/contexto")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);

    let wrong = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/reporte-ia/contexto")
                .header("X-Reporte-Token", "wrong")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    let ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/reporte-ia/contexto")
                .header("X-Reporte-Token", "tok-test-98765")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
}

#[tokio::test]
async fn palette_endpoint_responds_cleanly() {
    let (app, state, _dir) = setup_app();
    let pw_hash = hash_password_argon2id("pw").unwrap();
    {
        let conn = state.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('carol', ?1, 1, 1, 1)",
            [pw_hash],
        )
        .unwrap();
    }
    let (session, _csrf) = login_with_csrf(&app, "carol", "pw").await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/paleta?q=fire")
                .header(header::COOKIE, format!("midas_session={session}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let items = json["items"].as_array().unwrap();
    assert!(!items.is_empty());
}

#[tokio::test]
async fn bulk_confirm_operations_filters_by_asset_owner() {
    let (app, state, _dir) = setup_app();
    let pw_hash = hash_password_argon2id("pw").unwrap();
    {
        let conn = state.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('u1', ?1, 1, 1, 1)",
            [&pw_hash],
        )
        .unwrap();
        let u1 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('u2', ?1, 0, 1, 1)",
            [&pw_hash],
        )
        .unwrap();
        let u2 = conn.last_insert_rowid();

        conn.execute(
            "INSERT INTO assets (usuario_id, name, asset_type, currency) VALUES (?1, 'Asset1', 'stock', 'EUR')",
            [u1],
        )
        .unwrap();
        let a1 = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO assets (usuario_id, name, asset_type, currency) VALUES (?1, 'Asset2', 'stock', 'EUR')",
            [u2],
        )
        .unwrap();
        let a2 = conn.last_insert_rowid();

        conn.execute(
            "INSERT INTO operations (asset_id, type, date, quantity, unit_price, fee, status)
             VALUES (?1, 'compra', '2026-01-10', 1, 100, 0, 'pendiente')",
            params![a1],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO operations (asset_id, type, date, quantity, unit_price, fee, status)
             VALUES (?1, 'compra', '2026-01-11', 2, 50, 0, 'pendiente')",
            params![a2],
        )
        .unwrap();
    }

    let (session, csrf) = login_with_csrf(&app, "u1", "pw").await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/operaciones/confirmar-todas")
                .header(header::ACCEPT, "application/json")
                .header(
                    header::COOKIE,
                    format!("midas_session={session}; _csrf={csrf}"),
                )
                .header("X-CSRF-Token", &csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["confirmed"], 1);

    let (u1_status, u2_status): (String, String) = {
        let conn = state.conn.lock().unwrap();
        let s1 = conn
            .query_row(
                "SELECT o.status FROM operations o JOIN assets a ON a.id = o.asset_id
                 JOIN usuarios u ON u.id = a.usuario_id WHERE u.nombre = 'u1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let s2 = conn
            .query_row(
                "SELECT o.status FROM operations o JOIN assets a ON a.id = o.asset_id
                 JOIN usuarios u ON u.id = a.usuario_id WHERE u.nombre = 'u2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        (s1, s2)
    };
    assert_eq!(u1_status, "confirmed");
    assert_eq!(u2_status, "pendiente");
}

#[tokio::test]
async fn all_sidebar_routes_return_200_when_authenticated() {
    let (app, state, _dir) = setup_app();
    let pw_hash = hash_password_argon2id("pw").unwrap();
    {
        let conn = state.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('dana', ?1, 1, 1, 1)",
            [pw_hash],
        )
        .unwrap();
    }

    let (session, _csrf) = login_with_csrf(&app, "dana", "pw").await;
    let sidebar_routes = [
        "/",
        "/activos",
        "/operaciones",
        "/transacciones",
        "/presupuestos",
        "/metas",
        "/recurrentes",
        "/calendario",
        "/compartidos",
        "/analisis",
        "/rebalanceo",
        "/fiscalidad",
        "/fire",
        "/analisis/rebalanceo",
        "/analisis/fiscalidad",
        "/analisis/fire",
        "/ajustes",
    ];

    for route in sidebar_routes {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(route)
                    .header(header::COOKIE, format!("midas_session={session}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "sidebar route {route} should return 200"
        );
    }
}

#[tokio::test]
async fn csrf_form_accepts_both_underscore_csrf_and_csrf_token() {
    let (app, state, _dir) = setup_app();
    let pw_hash = hash_password_argon2id("pw123").unwrap();
    {
        let conn = state.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('eve', ?1, 1, 1, 1)",
            [pw_hash],
        )
        .unwrap();
    }

    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/entrar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let csrf = extract_cookie(&get_resp, "_csrf").unwrap();

    for field in ["_csrf", "csrf_token"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/entrar")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .header(header::COOKIE, format!("_csrf={csrf}"))
                    .body(Body::from(format!(
                        "nombre=eve&password=pw123&{field}={csrf}"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::SEE_OTHER,
            "CSRF form field {field} should be accepted"
        );
    }
}

#[tokio::test]
async fn sync_changes_and_apply_roundtrip() {
    let (app, state, _dir) = setup_app();
    state.set_setting("sync_token", "sync-secret-123").unwrap();

    // Unauthorized without session or token.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/sync/changes?since=0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Push a change using X-Sync-Token (bypasses CSRF).
    let payload = serde_json::json!({
        "changes": [{
            "id": 1,
            "device_id": "desktop-test",
            "entity_type": "transaction",
            "entity_id": 42,
            "action": "upsert",
            "payload_json": "{\"amount\":12.5}",
            "ts": "2026-12-25T20:00:00Z"
        }]
    });
    let apply_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sync/apply")
                .header(header::CONTENT_TYPE, "application/json")
                .header("X-Sync-Token", "sync-secret-123")
                .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(apply_resp.status(), StatusCode::OK);
    let body = apply_resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["applied"], 1);

    // Re-applying same change is idempotent.
    let apply_again = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sync/apply")
                .header(header::CONTENT_TYPE, "application/json")
                .header("X-Sync-Token", "sync-secret-123")
                .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(apply_again.status(), StatusCode::OK);
    let body2 = apply_again.into_body().collect().await.unwrap().to_bytes();
    let json2: serde_json::Value = serde_json::from_slice(&body2).unwrap();
    assert_eq!(json2["applied"], 0);

    // Pull changes back.
    let pull_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/sync/changes?since=0")
                .header("X-Sync-Token", "sync-secret-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pull_resp.status(), StatusCode::OK);
    let pull_body = pull_resp.into_body().collect().await.unwrap().to_bytes();
    let pull_json: serde_json::Value = serde_json::from_slice(&pull_body).unwrap();
    assert_eq!(pull_json["count"], 1);
    assert_eq!(pull_json["changes"][0]["device_id"], "desktop-test");
}

#[tokio::test]
async fn wrapped_png_returns_valid_png_and_supports_privacy_mode() {
    let (app, state, _dir) = setup_app();
    let pw_hash = hash_password_argon2id("pw").unwrap();
    {
        let conn = state.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('frank', ?1, 1, 1, 1)",
            [pw_hash],
        )
        .unwrap();
    }
    let (session, _csrf) = login_with_csrf(&app, "frank", "pw").await;

    for uri in ["/wrapped.png", "/wrapped.png?privacy=1"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::COOKIE, format!("midas_session={session}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/png")
        );
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        // PNG magic bytes: 89 50 4E 47 0D 0A 1A 0A
        assert!(bytes.len() > 100);
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    }
}

#[tokio::test]
async fn csrf_cookie_matches_meta_and_user_id_login_and_modals_and_registro() {
    let (app, state, _dir) = setup_app();
    let user_id: i64 = {
        let conn = state.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usuarios (nombre, password_hash, is_admin, onboarding_done, session_version)
             VALUES ('grace', NULL, 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.last_insert_rowid()
    };

    // Clean client (NO prior cookies): GET /entrar
    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/entrar")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let csrf = extract_cookie(&get_resp, "_csrf").expect("GET /entrar must set _csrf cookie");
    let body_bytes = get_resp.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8_lossy(&body_bytes);
    let expected_meta = format!("<meta name=\"csrf-token\" content=\"{csrf}\">");
    assert!(
        html.contains(&expected_meta),
        "HTML meta csrf-token must match Set-Cookie _csrf value"
    );
    assert!(
        html.contains("grace"),
        "entrar.html must render clickable user card for grace"
    );

    // POST /entrar with user_id + csrf_token + Cookie: _csrf=... -> 303 -> GET / -> 200 OK
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/entrar")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::COOKIE, format!("_csrf={csrf}"))
                .body(Body::from(format!("user_id={user_id}&csrf_token={csrf}")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::SEE_OTHER);
    let session = extract_cookie(&login_resp, "midas_session")
        .expect("POST /entrar with user_id must set midas_session");

    let dash_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/")
                .header(
                    header::COOKIE,
                    format!("midas_session={session}; _csrf={csrf}"),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dash_resp.status(), StatusCode::OK);
    let dash_html =
        String::from_utf8_lossy(&dash_resp.into_body().collect().await.unwrap().to_bytes())
            .into_owned();
    assert!(
        dash_html.contains("grace"),
        "base.html must render user.name"
    );

    // Verify /favicon.ico, /transacciones/nuevo, /operaciones/nueva return 200 OK
    for uri in [
        "/favicon.ico",
        "/transacciones/nuevo",
        "/operaciones/nueva",
        "/activos/nuevo",
        "/recurrentes/nuevo",
        "/metas/nueva",
        "/presupuestos/nuevo",
        "/compartidos/nuevo",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(
                        header::COOKIE,
                        format!("midas_session={session}; _csrf={csrf}"),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{uri} should return 200 OK");
    }

    // Verify POST /registro works with name + csrf_token
    state.set_setting("allow_registration", "1").unwrap();
    let reg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/registro")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::COOKIE, format!("_csrf={csrf}"))
                .body(Body::from(format!("name=heidi&csrf_token={csrf}")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), StatusCode::SEE_OTHER);
    assert!(extract_cookie(&reg_resp, "midas_session").is_some());
}
