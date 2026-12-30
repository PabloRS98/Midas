//! `midas-server`: Axum HTTP server, routes, security middleware, MiniJinja SSR,
//! embedded assets, background scheduler, and Telegram bot for Midas v2.0.

pub mod fx;
pub mod i18n;
pub mod routes;
pub mod scheduler;
pub mod security;
pub mod state;
pub mod telegram_bot;
pub mod templates;
pub mod valuation;

use axum::Router;
use axum::extract::Path;
use axum::middleware;
use axum::response::Response;
use axum::routing::{get, post};
use tower_http::compression::CompressionLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

use crate::routes::{
    analysis, assets, auth_routes, budgets_goals, dashboard, health, onboarding, operations,
    palette, recurring, reporte_ia, settings, splitwise, sync, transactions, wrapped,
};
use crate::security::{
    csrf_middleware, host_origin_middleware, optional_basic_auth_middleware,
    security_headers_middleware,
};
use crate::state::AppState;
use crate::templates::serve_static;

async fn static_handler(Path(path): Path<String>) -> Response {
    serve_static(&path)
}

async fn favicon_handler() -> Response {
    serve_static("favicon.ico")
}

/// Build the complete Axum [`Router`] from [`AppState`].
/// Reusable by integration tests and `midas-desktop`.
pub fn build_router(state: AppState) -> Router {
    let router = Router::new()
        // Health check
        .route("/salud", get(health::salud))
        // Static assets (rust-embed)
        .route("/static/{*path}", get(static_handler))
        .route("/favicon.ico", get(favicon_handler))
        // Auth & Users
        .route(
            "/entrar",
            get(auth_routes::login_get).post(auth_routes::login_post),
        )
        .route("/salir", post(auth_routes::logout_post))
        .route("/usuarios", post(auth_routes::create_user_post))
        .route("/registro", post(auth_routes::create_user_post))
        .route(
            "/usuarios/password",
            post(auth_routes::change_password_post),
        )
        .route("/usuarios/renombrar", post(auth_routes::rename_user_post))
        .route("/demo", post(auth_routes::demo_post))
        // Onboarding
        .route(
            "/bienvenida",
            get(onboarding::onboarding_get).post(onboarding::onboarding_post),
        )
        // Dashboard & Patrimony
        .route("/", get(dashboard::dashboard_get))
        .route("/fx", get(dashboard::fx_get))
        .route("/patrimonio/backup", get(dashboard::backup_download))
        .route(
            "/patrimonio/snapshot-manual",
            post(dashboard::snapshot_manual_post),
        )
        .route(
            "/patrimonio/snapshot-manual/{id}/eliminar",
            post(dashboard::snapshot_manual_delete),
        )
        .route("/api/refresh-prices", post(dashboard::refresh_prices_post))
        // Assets
        .route(
            "/activos",
            get(assets::assets_list).post(assets::assets_create),
        )
        .route("/activos/nuevo", get(assets::asset_new_modal))
        .route("/activos/buscar", get(assets::assets_search))
        .route("/activos/duplicados", get(assets::assets_duplicates))
        .route("/activos/fusionar", post(assets::assets_merge_post))
        .route("/activos/watchlist", post(assets::watchlist_add))
        .route("/activos/alertas", post(assets::alert_add))
        .route("/activos/{id}", get(assets::asset_detail))
        .route("/activos/{id}/intradia", get(assets::asset_intraday))
        .route("/activos/{id}/eliminar", post(assets::asset_soft_delete))
        .route("/activos/{id}/restaurar", post(assets::asset_restore))
        // Operations
        .route(
            "/operaciones",
            get(operations::operations_list).post(operations::operations_create),
        )
        .route("/operaciones/nueva", get(operations::operation_new_modal))
        .route(
            "/operaciones/confirmar-todas",
            post(operations::operations_confirm_all),
        )
        .route(
            "/operaciones/{id}/eliminar",
            post(operations::operation_delete),
        )
        .route(
            "/operaciones/{id}/borrar",
            post(operations::operation_delete),
        )
        .route(
            "/operaciones/importar",
            get(operations::operations_import_get).post(operations::operations_import_post),
        )
        .route(
            "/operaciones/importar/confirmar",
            post(operations::operations_import_confirm_post),
        )
        // Transactions, Categories, Rules, Undo
        .route(
            "/transacciones",
            get(transactions::transactions_list).post(transactions::transactions_create),
        )
        .route(
            "/transacciones/transferencia",
            post(transactions::transfer_create_post),
        )
        .route(
            "/transacciones/nuevo",
            get(transactions::transaction_new_modal),
        )
        .route(
            "/transacciones/{id}/borrar",
            post(transactions::transaction_delete),
        )
        .route(
            "/transacciones/confirmar-todas",
            post(transactions::transactions_confirm_all),
        )
        .route(
            "/transacciones/exportar.csv",
            get(transactions::transactions_export_csv),
        )
        .route(
            "/transacciones/voz",
            post(transactions::transactions_voice_post),
        )
        .route(
            "/transacciones/voz-audio",
            post(transactions::transactions_voice_audio_post),
        )
        .route(
            "/transacciones/importar",
            get(transactions::transactions_import_get).post(transactions::transactions_import_post),
        )
        .route(
            "/categorias",
            get(transactions::categories_get).post(transactions::categories_post),
        )
        .route(
            "/categorias/{id}/borrar",
            post(transactions::category_delete),
        )
        .route(
            "/reglas",
            get(transactions::rules_get).post(transactions::rules_post),
        )
        .route("/reglas/{id}/borrar", post(transactions::rule_delete))
        .route("/api/undo/{kind}/{id}", post(transactions::undo_post))
        // Budgets & Goals
        .route(
            "/presupuestos",
            get(budgets_goals::budgets_get).post(budgets_goals::budgets_post),
        )
        .route("/presupuestos/nuevo", get(budgets_goals::budget_new_modal))
        .route(
            "/metas",
            get(budgets_goals::goals_get).post(budgets_goals::goals_post),
        )
        .route("/metas/nueva", get(budgets_goals::goal_new_modal))
        // Recurring & Calendar
        .route(
            "/recurrentes",
            get(recurring::recurring_get).post(recurring::recurring_post),
        )
        .route("/recurrentes/nuevo", get(recurring::recurring_new_modal))
        .route("/calendario", get(recurring::calendar_get))
        .route("/calendario.ics", get(recurring::calendar_ics))
        // Shared expenses (Splitwise-like)
        .route(
            "/compartidos",
            get(splitwise::shared_get).post(splitwise::shared_post),
        )
        .route("/compartidos/nuevo", get(splitwise::shared_new_modal))
        // Analysis & top-level sidebar aliases
        .route("/analisis", get(analysis::analysis_get))
        .route("/analisis/rebalanceo", get(analysis::rebalance_get))
        .route("/analisis/fiscalidad", get(analysis::fiscal_get))
        .route("/analisis/fire", get(analysis::fire_get))
        .route("/rebalanceo", get(analysis::rebalance_get))
        .route("/fiscalidad", get(analysis::fiscal_get))
        .route("/fire", get(analysis::fire_get))
        // Midas Wrapped PNG summary card
        .route("/wrapped.png", get(wrapped::wrapped_png))
        // Differential sync API (Docker <-> Desktop)
        .route("/api/sync/changes", get(sync::sync_changes_get))
        .route("/api/sync/apply", post(sync::sync_apply_post))
        // Settings & BYOK tests
        .route(
            "/ajustes",
            get(settings::settings_get).post(settings::settings_post),
        )
        .route("/ajustes/export/json", get(settings::export_json_get))
        .route("/ajustes/import/json", post(settings::import_json_post))
        .route(
            "/ajustes/backup-cifrado",
            post(settings::backup_encrypted_post),
        )
        .route("/ajustes/byok/{service}", post(settings::byok_save_post))
        .route(
            "/ajustes/probar/{service}",
            post(settings::test_service_post),
        )
        .route(
            "/api/byok/{service}/test",
            post(settings::test_service_post),
        )
        // Auto-updater API (GitHub Releases)
        .route(
            "/api/actualizaciones/estado",
            get(settings::updates_status_get),
        )
        .route(
            "/api/actualizaciones/buscar",
            post(settings::updates_check_post),
        )
        .route(
            "/api/actualizaciones/config",
            post(settings::updates_config_post),
        )
        .route(
            "/api/actualizaciones/aplicar",
            post(settings::updates_apply_post),
        )
        // Command Palette API
        .route("/api/paleta", get(palette::palette_get))
        .route("/api/paleta/ejecutar", post(palette::palette_execute))
        // Generic AI Report API (X-Reporte-Token protected)
        .route(
            "/api/reporte-ia/contexto",
            get(reporte_ia::reporte_ia_contexto),
        )
        .route("/api/reporte-ia", post(reporte_ia::reporte_ia_post));

    router
        .layer(middleware::from_fn_with_state(
            state.clone(),
            csrf_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            optional_basic_auth_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            host_origin_middleware,
        ))
        .layer(middleware::from_fn(security_headers_middleware))
        .layer(RequestBodyLimitLayer::new(16 * 1024 * 1024))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
