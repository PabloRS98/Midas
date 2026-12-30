use std::collections::{HashMap, HashSet};

use axum::extract::{Multipart, Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form, Json};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::Utc;
use midas_core::importers::brokers::{
    BrokerFormat, ImportedBrokerOp, detect_broker_format, parse_broker_csv,
    parse_trade_republic_csv,
};
use minijinja::context;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::{Connection, params};
use rust_decimal::prelude::ToPrimitive;
use serde::Deserialize;
use serde_json::json;

use crate::security::{CsrfToken, ensure_csrf_for_render, require_user};
use crate::state::AppState;
use crate::templates::{
    avatar_hue, avatar_initials, format_eur, load_user_context, month_label_es, render_page,
};

#[derive(Debug, Default, Deserialize)]
pub struct OperationsQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub asset_id: Option<i64>,
    #[serde(default)]
    pub toast: Option<String>,
    #[serde(default)]
    pub toast_type: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct OperationForm {
    pub asset_id: i64,
    #[serde(rename = "type")]
    pub op_type: String,
    pub date: String,
    pub quantity: f64,
    pub unit_price: f64,
    #[serde(default)]
    pub fee: f64,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BrokerImportConfirmForm {
    #[serde(default)]
    pub account_id: Option<String>,
    pub payload_b64: String,
}

fn redirect_operations_toast(msg: &str, kind: &str) -> Response {
    let encoded = utf8_percent_encode(msg, NON_ALPHANUMERIC).to_string();
    Redirect::to(&format!("/operaciones?toast={encoded}&toast_type={kind}")).into_response()
}

fn load_user_accounts(conn: &Connection, uid: i64) -> Vec<serde_json::Value> {
    let mut accounts = Vec::new();
    if let Ok(mut stmt) =
        conn.prepare("SELECT id, name, kind FROM accounts WHERE usuario_id = ?1 ORDER BY name ASC")
        && let Ok(rows) = stmt.query_map([uid], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "kind": r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            }))
        })
    {
        for row in rows.flatten() {
            accounts.push(row);
        }
    }
    accounts
}

fn load_existing_import_hashes(conn: &Connection, uid: i64) -> HashSet<String> {
    let mut hashes = HashSet::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT o.import_hash
         FROM operations o
         JOIN assets a ON a.id = o.asset_id
         WHERE a.usuario_id = ?1 AND o.import_hash IS NOT NULL AND o.import_hash != ''",
    ) && let Ok(rows) = stmt.query_map([uid], |r| r.get::<_, String>(0))
    {
        for h in rows.flatten() {
            hashes.insert(h);
        }
    }
    hashes
}

fn verify_user_account(conn: &Connection, uid: i64, account_id: Option<i64>) -> Option<i64> {
    let aid = account_id?;
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM accounts WHERE id = ?1 AND usuario_id = ?2",
            params![aid, uid],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if exists > 0 { Some(aid) } else { None }
}

fn infer_asset_type(name: &str) -> (&'static str, &'static str) {
    let lower = name.to_ascii_lowercase();
    if lower.contains("etf")
        || lower.contains("ucits")
        || lower.contains("ishares")
        || lower.contains("vanguard")
        || lower.contains("amundi")
        || lower.contains("xtrackers")
        || lower.contains("spdr")
        || lower.contains("invesco")
    {
        ("etf", "etf")
    } else {
        ("accion", "accion")
    }
}

fn commit_broker_ops(
    conn: &Connection,
    uid: i64,
    account_id: Option<i64>,
    ops: &[ImportedBrokerOp],
) -> Result<(usize, usize), rusqlite::Error> {
    let account_id = verify_user_account(conn, uid, account_id);
    let tx = conn.unchecked_transaction()?;

    let mut existing_hashes = load_existing_import_hashes(&tx, uid);
    let mut by_isin: HashMap<String, i64> = HashMap::new();
    let mut by_ticker: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, isin, ticker FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL",
        )?;
        let rows = stmt.query_map([uid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows.flatten() {
            if let Some(isin) = row.1.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                by_isin.insert(isin.to_ascii_lowercase(), row.0);
            }
            if let Some(ticker) = row.2.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                by_ticker.insert(ticker.to_ascii_lowercase(), row.0);
            }
        }
    }

    let mut imported = 0usize;
    let mut duplicates = 0usize;

    for op in ops {
        if existing_hashes.contains(&op.import_hash) {
            duplicates += 1;
            continue;
        }

        let isin_key = op.isin.as_deref().map(|s| s.trim().to_ascii_lowercase());
        let ticker_key = op.ticker.as_deref().map(|s| s.trim().to_ascii_lowercase());

        let asset_id = isin_key
            .as_deref()
            .and_then(|k| by_isin.get(k).copied())
            .or_else(|| {
                ticker_key
                    .as_deref()
                    .and_then(|k| by_ticker.get(k).copied())
            });

        let asset_id = match asset_id {
            Some(id) => id,
            None => {
                let (asset_type, asset_subtype) = infer_asset_type(&op.name);
                let name = if op.name.trim().is_empty() {
                    op.symbol.trim()
                } else {
                    op.name.trim()
                };
                tx.execute(
                    "INSERT INTO assets (usuario_id, name, asset_type, asset_subtype, currency, ticker, isin, account_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, CURRENT_TIMESTAMP)",
                    params![
                        uid,
                        name,
                        asset_type,
                        asset_subtype,
                        op.currency,
                        op.ticker.as_deref(),
                        op.isin.as_deref(),
                        account_id,
                    ],
                )?;
                let new_id = tx.last_insert_rowid();
                if let Some(k) = isin_key {
                    by_isin.insert(k, new_id);
                }
                if let Some(k) = ticker_key {
                    by_ticker.insert(k, new_id);
                }
                new_id
            }
        };

        let source = format!("{:?}", op.broker).to_ascii_lowercase();
        let qty = op.quantity.to_f64().unwrap_or(0.0);
        let price = op.unit_price.to_f64().unwrap_or(0.0);
        let fee = op.fee.to_f64().unwrap_or(0.0);

        tx.execute(
            "INSERT INTO operations (asset_id, account_id, type, date, quantity, unit_price, fee, status, source, import_hash, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'confirmado', ?8, ?9, CURRENT_TIMESTAMP)",
            params![
                asset_id,
                account_id,
                op.op_type.as_str(),
                op.date.format("%Y-%m-%d").to_string(),
                qty,
                price,
                fee,
                source,
                op.import_hash,
            ],
        )?;
        existing_hashes.insert(op.import_hash.clone());
        imported += 1;
    }

    tx.commit()?;
    Ok((imported, duplicates))
}

fn parse_broker_choice(raw: &str, bytes: &[u8]) -> BrokerFormat {
    match raw.trim().to_ascii_lowercase().as_str() {
        "trade_republic" | "traderepublic" | "tr" => BrokerFormat::TradeRepublic,
        "degiro" => BrokerFormat::Degiro,
        "ibkr" | "interactive_brokers" => BrokerFormat::Ibkr,
        "myinvestor" => BrokerFormat::MyInvestor,
        "indexa" => BrokerFormat::Indexa,
        "revolut" | "revolut_csv" => BrokerFormat::RevolutCsv,
        "generic" | "generico" => BrokerFormat::Generic,
        _ => detect_broker_format(bytes),
    }
}

/// `GET /operaciones`
pub async fn operations_list(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Query(query): Query<OperationsQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, ops, pending_count) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut ops = Vec::new();
        let sql = "SELECT o.id, o.asset_id, a.name, o.type, o.date, o.quantity, o.unit_price, o.fee, o.status, o.source, ac.name, a.currency, o.notes
                   FROM operations o
                   JOIN assets a ON a.id = o.asset_id
                   LEFT JOIN accounts ac ON ac.id = COALESCE(o.account_id, a.account_id)
                   WHERE a.usuario_id = ?1
                     AND (?2 IS NULL OR o.status = ?2)
                     AND (?3 IS NULL OR o.asset_id = ?3)
                   ORDER BY o.date DESC, o.id DESC
                   LIMIT 250";
        if let Ok(mut stmt) = conn.prepare(sql)
            && let Ok(rows) =
                stmt.query_map(params![uid, query.status.as_deref(), query.asset_id], |r| {
                    let asset_name: String = r.get(2)?;
                    let date: String = r.get(4)?;
                    let quantity: f64 = r.get(5)?;
                    let unit_price: f64 = r.get(6)?;
                    let fee: f64 = r.get(7)?;
                    let account_name: Option<String> = r.get(10)?;
                    let currency: String = r.get(11)?;
                    let notes: Option<String> = r.get(12)?;
                    let importe = quantity * unit_price;
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "asset_id": r.get::<_, i64>(1)?,
                        "asset_name": asset_name,
                        "avatar_initials": avatar_initials(&asset_name),
                        "avatar_hue": avatar_hue(&asset_name),
                        "type": r.get::<_, String>(3)?,
                        "date": date,
                        "mes_label": month_label_es(&date),
                        "quantity": quantity,
                        "unit_price": unit_price,
                        "unit_price_fmt": format_eur(unit_price),
                        "importe": (importe * 100.0).round() / 100.0,
                        "importe_fmt": format_eur(importe),
                        "fee": fee,
                        "fee_fmt": format_eur(fee),
                        "status": r.get::<_, String>(8)?,
                        "source": r.get::<_, String>(9)?,
                        "account_name": account_name.unwrap_or_default(),
                        "currency": currency,
                        "notes": notes.unwrap_or_default(),
                    }))
                })
        {
            for row in rows.flatten() {
                ops.push(row);
            }
        }
        let pending_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM operations o
                 JOIN assets a ON a.id = o.asset_id
                 WHERE a.usuario_id = ?1 AND o.status IN ('pendiente', 'pending')",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        (user, ops, pending_count)
    };

    let flash_toast = query
        .toast
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|msg| {
            let kind = match query.toast_type.as_deref() {
                Some("success") => "success",
                Some("error") => "error",
                Some("warning") => "warning",
                _ => "info",
            };
            json!({ "message": msg, "kind": kind })
        });

    render_page(
        &state,
        "operaciones.html",
        "/operaciones",
        user.as_ref(),
        &csrf,
        context! {
            operations => ops,
            pending_count => pending_count,
            flash_toast => flash_toast,
        },
    )
}

/// `POST /operaciones`
pub async fn operations_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<OperationForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let owns_asset: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE id = ?1 AND usuario_id = ?2",
                params![form.asset_id, uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if owns_asset > 0 {
            let _ = conn.execute(
                "INSERT INTO operations (asset_id, type, date, quantity, unit_price, fee, status, source, notes, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'confirmed', 'manual', ?7, CURRENT_TIMESTAMP)",
                params![
                    form.asset_id,
                    form.op_type.trim(),
                    form.date.trim(),
                    form.quantity,
                    form.unit_price,
                    form.fee,
                    form.notes.as_deref(),
                ],
            );
        }
    }
    state.invalidate_evolution_cache();
    Redirect::to("/operaciones").into_response()
}

/// `POST /operaciones/confirmar-todas` — bulk confirm **filtering by `assets.usuario_id`** (fixes v1 500 bug).
pub async fn operations_confirm_all(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let updated = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        conn.execute(
            "UPDATE operations SET status = 'confirmed'
             WHERE status IN ('pendiente', 'pending')
               AND asset_id IN (SELECT id FROM assets WHERE usuario_id = ?1)",
            [uid],
        )
        .unwrap_or(0)
    };
    state.invalidate_evolution_cache();
    let wants_json = headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.contains("application/json"))
        .unwrap_or(false);
    if wants_json {
        return Json(json!({ "ok": true, "confirmed": updated })).into_response();
    }
    Redirect::to("/operaciones").into_response()
}

/// `POST /operaciones/{id}/eliminar`
pub async fn operation_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let _ = conn.execute(
            "DELETE FROM operations WHERE id = ?1 AND asset_id IN (SELECT id FROM assets WHERE usuario_id = ?2)",
            params![id, uid],
        );
    }
    state.invalidate_evolution_cache();
    Redirect::to("/operaciones").into_response()
}

/// `GET /operaciones/nueva` — HTMX modal form for creating an investment operation.
pub async fn operation_new_modal(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    Query(query): Query<OperationsQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let (user, asset_options) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let user = load_user_context(&conn, uid);
        let mut opts = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT id, name FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL ORDER BY name ASC",
        ) && let Ok(rows) = stmt.query_map([uid], |r| {
            let id: i64 = r.get(0)?;
            let name: String = r.get(1)?;
            Ok(json!({
                "value": id.to_string(),
                "label": name,
                "selected": query.asset_id == Some(id),
            }))
        }) {
            for row in rows.flatten() {
                opts.push(row);
            }
        }
        (user, opts)
    };
    let fields = vec![
        json!({ "name": "asset_id", "label": "Activo", "kind": "select", "required": true, "options": asset_options }),
        json!({
            "name": "type",
            "label": "Tipo",
            "kind": "select",
            "required": true,
            "options": [
                { "value": "compra", "label": "Compra", "selected": true },
                { "value": "venta", "label": "Venta", "selected": false },
                { "value": "dividendo", "label": "Dividendo", "selected": false },
            ]
        }),
        json!({ "name": "date", "label": "Fecha", "kind": "date", "value": today, "required": true }),
        json!({ "name": "quantity", "label": "Cantidad", "kind": "number", "step": "any", "placeholder": "1", "required": true }),
        json!({ "name": "unit_price", "label": "Precio unitario", "kind": "number", "step": "0.01", "placeholder": "0.00", "required": true }),
        json!({ "name": "fee", "label": "Comisión", "kind": "number", "step": "0.01", "value": "0", "required": false }),
        json!({ "name": "notes", "label": "Notas", "kind": "text", "required": false }),
    ];
    render_page(
        &state,
        "partials/modal.html",
        "/operaciones/nueva",
        user.as_ref(),
        &csrf,
        context! {
            action => "/operaciones",
            method => "post",
            fields => fields,
            submit_label => "Guardar operación",
        },
    )
}

/// `GET /operaciones/importar`
pub async fn operations_import_get(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);
    let (user, accounts) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        (
            load_user_context(&conn, uid),
            load_user_accounts(&conn, uid),
        )
    };
    render_page(
        &state,
        "import_ops.html",
        "/operaciones/importar",
        user.as_ref(),
        &csrf,
        context! {
            accounts => accounts,
            selected_account_id => Option::<i64>::None,
            selected_broker => "auto",
            preview_rows => Option::<Vec<serde_json::Value>>::None,
            skipped_summary => Vec::<serde_json::Value>::new(),
            parse_errors => Vec::<String>::new(),
            payload_b64 => "",
            new_count => 0usize,
            dup_count => 0usize,
        },
    )
}

/// `POST /operaciones/importar` — real multipart upload for broker CSV preview (or direct confirm when `confirm=1`).
pub async fn operations_import_post(
    State(state): State<AppState>,
    csrf_ext: Option<Extension<CsrfToken>>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let csrf = ensure_csrf_for_render(csrf_ext.as_ref().map(|e| &e.0), &headers);

    let mut broker_raw = String::from("auto");
    let mut account_id: Option<i64> = None;
    let mut confirm = false;
    let mut file_bytes: Vec<u8> = Vec::new();

    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "broker" | "formato" => {
                if let Ok(text) = field.text().await {
                    broker_raw = text;
                }
            }
            "account_id" => {
                if let Ok(text) = field.text().await {
                    account_id = text.trim().parse::<i64>().ok();
                }
            }
            "confirm" => {
                if let Ok(text) = field.text().await {
                    confirm = text.trim() == "1" || text.trim().eq_ignore_ascii_case("true");
                }
            }
            "file" | "archivo" => {
                if let Ok(bytes) = field.bytes().await {
                    file_bytes = bytes.to_vec();
                }
            }
            _ => {}
        }
    }

    let (user, accounts, existing_hashes) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        (
            load_user_context(&conn, uid),
            load_user_accounts(&conn, uid),
            load_existing_import_hashes(&conn, uid),
        )
    };

    if file_bytes.is_empty() {
        return render_page(
            &state,
            "import_ops.html",
            "/operaciones/importar",
            user.as_ref(),
            &csrf,
            context! {
                accounts => accounts,
                selected_account_id => account_id,
                selected_broker => broker_raw,
                preview_rows => Option::<Vec<serde_json::Value>>::None,
                skipped_summary => Vec::<serde_json::Value>::new(),
                parse_errors => vec!["No se ha recibido ningún archivo CSV.".to_string()],
                payload_b64 => "",
                new_count => 0usize,
                dup_count => 0usize,
            },
        );
    }

    let detected_broker = parse_broker_choice(&broker_raw, &file_bytes);
    let (ops, skipped_map, parse_errors) = if detected_broker == BrokerFormat::TradeRepublic {
        match parse_trade_republic_csv(&file_bytes) {
            Ok(report) => (report.ops, report.skipped, report.errors),
            Err(e) => (Vec::new(), Default::default(), vec![e.to_string()]),
        }
    } else {
        match parse_broker_csv(&file_bytes, detected_broker) {
            Ok(list) => (list, Default::default(), Vec::new()),
            Err(e) => (Vec::new(), Default::default(), vec![e.to_string()]),
        }
    };

    if confirm {
        let result = {
            let conn = state.conn.lock().expect("db mutex poisoned");
            commit_broker_ops(&conn, uid, account_id, &ops)
        };
        return match result {
            Ok((imported, duplicates)) => {
                let state_bg = state.clone();
                tokio::spawn(async move {
                    state_bg.invalidate_evolution_cache();
                    tracing::info!("background price refresh scheduled after operations import");
                });
                let msg =
                    format!("Importadas {imported} operaciones ({duplicates} duplicadas omitidas)");
                redirect_operations_toast(&msg, "success")
            }
            Err(e) => redirect_operations_toast(&format!("Error al importar: {e}"), "error"),
        };
    }

    let mut new_count = 0usize;
    let mut dup_count = 0usize;
    let preview_rows: Vec<serde_json::Value> = ops
        .iter()
        .map(|op| {
            let is_dup = existing_hashes.contains(&op.import_hash);
            if is_dup {
                dup_count += 1;
            } else {
                new_count += 1;
            }
            let ident = op
                .isin
                .as_deref()
                .or(op.ticker.as_deref())
                .unwrap_or(&op.symbol);
            json!({
                "date": op.date.format("%Y-%m-%d").to_string(),
                "asset": op.name,
                "ident": ident,
                "type": op.op_type.as_str(),
                "quantity": op.quantity.normalize().to_string(),
                "price": format_eur(op.unit_price.to_f64().unwrap_or(0.0)),
                "fee": format_eur(op.fee.to_f64().unwrap_or(0.0)),
                "currency": op.currency,
                "status": if is_dup { "Duplicada" } else { "Nueva" },
                "is_dup": is_dup,
            })
        })
        .collect();

    let skipped_summary: Vec<serde_json::Value> = skipped_map
        .into_iter()
        .map(|(reason, count)| json!({ "reason": reason, "count": count }))
        .collect();

    let payload_b64 = serde_json::to_vec(&ops)
        .map(|bytes| BASE64.encode(bytes))
        .unwrap_or_default();

    render_page(
        &state,
        "import_ops.html",
        "/operaciones/importar",
        user.as_ref(),
        &csrf,
        context! {
            accounts => accounts,
            selected_account_id => account_id,
            selected_broker => broker_raw,
            detected_broker => format!("{detected_broker:?}"),
            preview_rows => preview_rows,
            skipped_summary => skipped_summary,
            parse_errors => parse_errors,
            payload_b64 => payload_b64,
            new_count => new_count,
            dup_count => dup_count,
        },
    )
}

/// `POST /operaciones/importar/confirmar` — commits the base64-encoded preview payload atomically.
pub async fn operations_import_confirm_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<BrokerImportConfirmForm>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };

    let account_id = form
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok());

    let decoded = match BASE64.decode(form.payload_b64.trim()) {
        Ok(bytes) => bytes,
        Err(_) => {
            return redirect_operations_toast(
                "No se pudo leer la vista previa de importación.",
                "error",
            );
        }
    };
    let ops: Vec<ImportedBrokerOp> = match serde_json::from_slice(&decoded) {
        Ok(v) => v,
        Err(_) => {
            return redirect_operations_toast("Datos de importación inválidos.", "error");
        }
    };

    let result = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        commit_broker_ops(&conn, uid, account_id, &ops)
    };

    match result {
        Ok((imported, duplicates)) => {
            let state_bg = state.clone();
            tokio::spawn(async move {
                state_bg.invalidate_evolution_cache();
                tracing::info!("background price refresh scheduled after operations import");
            });
            let msg =
                format!("Importadas {imported} operaciones ({duplicates} duplicadas omitidas)");
            redirect_operations_toast(&msg, "success")
        }
        Err(e) => redirect_operations_toast(&format!("Error al importar: {e}"), "error"),
    }
}
