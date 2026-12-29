use std::path::Path;

use rusqlite::{Connection, backup::Backup};
use serde::{Deserialize, Serialize};

use crate::db::{column_exists, integrity_check, table_exists};
use crate::models::{AssetSubtype, UserModules};
use crate::{MidasError, Result};

pub const V2_SCHEMA_VERSION: &str = "midas_v2_0001";

const V1_TABLES: &[&str] = &[
    "usuarios",
    "accounts",
    "assets",
    "operations",
    "categories",
    "transactions",
    "recurring_transactions",
    "net_worth_snapshots",
    "net_worth_intraday",
    "price_history",
    "benchmarks",
    "watchlist",
    "alertas",
    "pesos_objetivo",
    "alembic_version",
];

const V2_TABLES: &[&str] = &[
    "transaction_splits",
    "tags",
    "transaction_tags",
    "attachments",
    "auto_rules",
    "budget_envelopes",
    "savings_goals",
    "goal_contributions",
    "shared_groups",
    "shared_members",
    "shared_expenses",
    "shared_expense_shares",
    "shared_settlements",
    "import_profiles",
    "app_settings",
    "telegram_link_codes",
    "alert_deliveries",
    "sync_changelog",
    "asset_class_targets",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationReport {
    pub schema_version: String,
    pub previous_version: Option<String>,
    pub backup_created: Option<String>,
    pub integrity_ok: bool,
    pub table_counts: Vec<(String, i64)>,
}

/// Take an online SQLite backup to `dest_path`, restrict permissions to `0600` on Unix,
/// and verify integrity of the backup copy.
pub fn backup_before_migration(src: &Connection, dest_path: &Path) -> Result<()> {
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut dst = Connection::open(dest_path)?;
    {
        let backup = Backup::new(src, &mut dst)?;
        backup.run_to_completion(100, std::time::Duration::from_millis(10), None)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(dest_path, perms)?;
    }
    if !integrity_check(&dst)? {
        return Err(MidasError::Migration(
            "pre-v2 backup failed PRAGMA integrity_check".to_string(),
        ));
    }
    Ok(())
}

/// Read the current `alembic_version.version_num` if present.
pub fn read_schema_version(conn: &Connection) -> Result<Option<String>> {
    if !table_exists(conn, "alembic_version")? {
        return Ok(None);
    }
    let ver: Option<String> = conn
        .query_row("SELECT version_num FROM alembic_version LIMIT 1", [], |r| {
            r.get(0)
        })
        .ok();
    Ok(ver)
}

/// Execute automatic, idempotent v1 → v2 SQLite migration.
///
/// If `backups_dir` is provided and an existing v1 database has not yet reached
/// `V2_SCHEMA_VERSION`, an online backup is written to `<backups_dir>/finance-pre-v2.db`
/// (`0600` on Unix) and verified with `PRAGMA integrity_check` before any mutation.
pub fn migrate(conn: &mut Connection, backups_dir: Option<&Path>) -> Result<MigrationReport> {
    let had_usuarios = table_exists(conn, "usuarios")?;
    let previous_version = read_schema_version(conn)?;

    let mut backup_created = None;
    let is_already_v2 = previous_version.as_deref() == Some(V2_SCHEMA_VERSION);
    if had_usuarios
        && !is_already_v2
        && let Some(dir) = backups_dir
    {
        let backup_path = dir.join("finance-pre-v2.db");
        if !backup_path.exists() {
            backup_before_migration(conn, &backup_path)?;
            backup_created = Some(backup_path.display().to_string());
        }
    }

    // 1. Ensure all 15 v1 base tables exist (supports empty DB / pre-Alembic DB).
    create_v1_base_tables(conn)?;

    // 2. Add v2 columns idempotently to existing v1 tables.
    add_v2_columns(conn)?;

    // 3. Rebuild `net_worth_snapshots` safely if its UNIQUE constraint is still (usuario_id, date).
    rebuild_net_worth_snapshots_if_needed(conn)?;

    // 4. Backfill v2 defaults (asset_subtype, visible_modules, is_admin, recurring_period).
    backfill_v2_defaults(conn)?;

    // 5. Create all v2 tables (`IF NOT EXISTS`).
    create_v2_tables(conn)?;

    // 6. Migrate existing `categories.keywords` into `auto_rules` (if empty for that user).
    migrate_category_keywords_to_rules(conn)?;

    // 7. Record v2 schema version in `alembic_version`.
    conn.execute("DELETE FROM alembic_version", [])?;
    conn.execute(
        "INSERT INTO alembic_version (version_num) VALUES (?1)",
        [V2_SCHEMA_VERSION],
    )?;

    let integrity_ok = integrity_check(conn)?;
    if !integrity_ok {
        return Err(MidasError::Migration(
            "database failed PRAGMA integrity_check after migration".to_string(),
        ));
    }

    let table_counts = collect_table_counts(conn)?;
    Ok(MigrationReport {
        schema_version: V2_SCHEMA_VERSION.to_string(),
        previous_version,
        backup_created,
        integrity_ok,
        table_counts,
    })
}

fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<()> {
    if !column_exists(conn, table, column)? {
        conn.execute(
            &format!("ALTER TABLE \"{table}\" ADD COLUMN {column} {definition}"),
            [],
        )?;
    }
    Ok(())
}

fn create_v1_base_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS alembic_version (
            version_num VARCHAR(32) NOT NULL,
            CONSTRAINT alembic_version_pkc PRIMARY KEY (version_num)
        );

        CREATE TABLE IF NOT EXISTS usuarios (
            id INTEGER NOT NULL PRIMARY KEY,
            nombre VARCHAR(40) NOT NULL UNIQUE,
            password_hash VARCHAR(255),
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE IF NOT EXISTS accounts (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(80) NOT NULL,
            kind VARCHAR(8) NOT NULL DEFAULT 'banco',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            CONSTRAINT uq_accounts_usuario_name UNIQUE (usuario_id, name),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS ix_accounts_usuario_id ON accounts (usuario_id);

        CREATE TABLE IF NOT EXISTS assets (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(120) NOT NULL,
            asset_type VARCHAR(16) NOT NULL,
            currency VARCHAR(3) NOT NULL DEFAULT 'EUR',
            ticker VARCHAR(40),
            isin VARCHAR(20),
            region VARCHAR(40),
            sector VARCHAR(40),
            exposure_currency VARCHAR(3),
            quantity FLOAT,
            current_price FLOAT,
            last_price_update DATETIME,
            manual_value FLOAT,
            previous_close FLOAT,
            avg_cost_override FLOAT,
            account_id INTEGER,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE,
            FOREIGN KEY(account_id) REFERENCES accounts (id)
        );
        CREATE INDEX IF NOT EXISTS ix_assets_usuario_id ON assets (usuario_id);

        CREATE TABLE IF NOT EXISTS operations (
            id INTEGER NOT NULL PRIMARY KEY,
            asset_id INTEGER NOT NULL,
            account_id INTEGER,
            type VARCHAR(16) NOT NULL,
            date DATE NOT NULL,
            quantity FLOAT NOT NULL,
            unit_price FLOAT NOT NULL,
            fee FLOAT NOT NULL DEFAULT 0,
            status VARCHAR(10) NOT NULL DEFAULT 'confirmed',
            source VARCHAR(20) NOT NULL DEFAULT 'manual',
            import_hash VARCHAR(64),
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(asset_id) REFERENCES assets (id),
            FOREIGN KEY(account_id) REFERENCES accounts (id)
        );
        CREATE INDEX IF NOT EXISTS ix_operations_asset_id ON operations (asset_id);
        CREATE INDEX IF NOT EXISTS ix_operations_date ON operations (date);
        CREATE INDEX IF NOT EXISTS ix_operations_import_hash ON operations (import_hash);
        CREATE UNIQUE INDEX IF NOT EXISTS uq_operations_import_hash_asset ON operations (import_hash, asset_id);

        CREATE TABLE IF NOT EXISTS categories (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(60) NOT NULL,
            keywords TEXT NOT NULL DEFAULT '',
            budget_limit NUMERIC(12, 2),
            CONSTRAINT uq_categories_usuario_name UNIQUE (usuario_id, name),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS ix_categories_usuario_id ON categories (usuario_id);

        CREATE TABLE IF NOT EXISTS transactions (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            date DATE NOT NULL,
            type VARCHAR(12) NOT NULL,
            category_id INTEGER,
            amount NUMERIC(12, 2) NOT NULL,
            description VARCHAR(255) NOT NULL DEFAULT '',
            status VARCHAR(10) NOT NULL DEFAULT 'confirmed',
            source VARCHAR(20) NOT NULL DEFAULT 'manual',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(category_id) REFERENCES categories (id),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS ix_transactions_date ON transactions (date);
        CREATE INDEX IF NOT EXISTS ix_transactions_usuario_id ON transactions (usuario_id);

        CREATE TABLE IF NOT EXISTS recurring_transactions (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(120) NOT NULL,
            type VARCHAR(12) NOT NULL,
            amount NUMERIC(12, 2) NOT NULL,
            currency VARCHAR(3) NOT NULL DEFAULT 'EUR',
            category_id INTEGER,
            interval_months INTEGER NOT NULL DEFAULT 1,
            day_of_month INTEGER NOT NULL DEFAULT 1,
            start_date DATE NOT NULL,
            active BOOLEAN NOT NULL DEFAULT 1,
            last_generated DATE,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE,
            FOREIGN KEY(category_id) REFERENCES categories (id)
        );
        CREATE INDEX IF NOT EXISTS ix_recurring_transactions_usuario_id ON recurring_transactions (usuario_id);

        CREATE TABLE IF NOT EXISTS net_worth_snapshots (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            date DATE NOT NULL,
            total_value FLOAT NOT NULL,
            manual_value FLOAT,
            source VARCHAR(16) NOT NULL DEFAULT 'auto',
            CONSTRAINT uq_snapshots_usuario_date_source UNIQUE (usuario_id, date, source),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS ix_net_worth_snapshots_usuario_id ON net_worth_snapshots (usuario_id);

        CREATE TABLE IF NOT EXISTS net_worth_intraday (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            ts DATETIME NOT NULL,
            total_value FLOAT NOT NULL,
            invested_value FLOAT NOT NULL,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS ix_net_worth_intraday_ts ON net_worth_intraday (ts);
        CREATE INDEX IF NOT EXISTS ix_net_worth_intraday_usuario_id ON net_worth_intraday (usuario_id);

        CREATE TABLE IF NOT EXISTS price_history (
            id INTEGER NOT NULL PRIMARY KEY,
            symbol VARCHAR(40) NOT NULL,
            date DATE NOT NULL,
            price FLOAT NOT NULL,
            CONSTRAINT uq_price_history_symbol_date UNIQUE (symbol, date)
        );
        CREATE INDEX IF NOT EXISTS ix_price_history_symbol ON price_history (symbol);

        CREATE TABLE IF NOT EXISTS benchmarks (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            clave VARCHAR(40) NOT NULL,
            label VARCHAR(60) NOT NULL,
            symbol VARCHAR(40) NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            CONSTRAINT uq_benchmarks_usuario_clave UNIQUE (usuario_id, clave),
            CONSTRAINT uq_benchmarks_usuario_symbol UNIQUE (usuario_id, symbol),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS ix_benchmarks_usuario_id ON benchmarks (usuario_id);

        CREATE TABLE IF NOT EXISTS watchlist (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            ticker VARCHAR(40) NOT NULL,
            name VARCHAR(120) NOT NULL,
            asset_type VARCHAR(16) NOT NULL,
            currency VARCHAR(3) NOT NULL DEFAULT 'EUR',
            current_price FLOAT,
            previous_close FLOAT,
            last_price_update DATETIME,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            CONSTRAINT uq_watchlist_usuario_ticker UNIQUE (usuario_id, ticker),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS ix_watchlist_usuario_id ON watchlist (usuario_id);

        CREATE TABLE IF NOT EXISTS alertas (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            asset_id INTEGER NOT NULL,
            tipo VARCHAR(12) NOT NULL,
            valor FLOAT NOT NULL,
            activa BOOLEAN NOT NULL DEFAULT 1,
            ultimo_disparo DATETIME,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE,
            FOREIGN KEY(asset_id) REFERENCES assets (id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS ix_alertas_asset_id ON alertas (asset_id);
        CREATE INDEX IF NOT EXISTS ix_alertas_usuario_id ON alertas (usuario_id);

        CREATE TABLE IF NOT EXISTS pesos_objetivo (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            asset_id INTEGER NOT NULL,
            porcentaje FLOAT NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(asset_id) REFERENCES assets (id) ON DELETE CASCADE,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        CREATE UNIQUE INDEX IF NOT EXISTS ix_pesos_objetivo_asset_id ON pesos_objetivo (asset_id);
        CREATE INDEX IF NOT EXISTS ix_pesos_objetivo_usuario_id ON pesos_objetivo (usuario_id);
        "#,
    )?;
    Ok(())
}

fn add_v2_columns(conn: &Connection) -> Result<()> {
    // usuarios
    add_column_if_missing(conn, "usuarios", "is_admin", "BOOLEAN NOT NULL DEFAULT 0")?;
    add_column_if_missing(conn, "usuarios", "lang", "VARCHAR(8) NOT NULL DEFAULT 'es'")?;
    add_column_if_missing(
        conn,
        "usuarios",
        "tema",
        "VARCHAR(32) NOT NULL DEFAULT 'midnight-blue'",
    )?;
    add_column_if_missing(conn, "usuarios", "visible_modules", "TEXT")?;
    add_column_if_missing(conn, "usuarios", "custom_colors", "TEXT")?;
    add_column_if_missing(
        conn,
        "usuarios",
        "budget_mode",
        "VARCHAR(16) NOT NULL DEFAULT 'limites'",
    )?;
    add_column_if_missing(
        conn,
        "usuarios",
        "onboarding_done",
        "BOOLEAN NOT NULL DEFAULT 0",
    )?;
    add_column_if_missing(
        conn,
        "usuarios",
        "session_version",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    add_column_if_missing(conn, "usuarios", "telegram_chat_id", "VARCHAR(64)")?;
    add_column_if_missing(conn, "usuarios", "telegram_prefs", "TEXT")?;
    add_column_if_missing(
        conn,
        "usuarios",
        "privacy_hide_pct",
        "BOOLEAN NOT NULL DEFAULT 0",
    )?;

    // accounts
    add_column_if_missing(
        conn,
        "accounts",
        "balance_mode",
        "VARCHAR(12) NOT NULL DEFAULT 'manual'",
    )?;
    add_column_if_missing(
        conn,
        "accounts",
        "initial_balance",
        "TEXT NOT NULL DEFAULT '0'",
    )?;
    add_column_if_missing(
        conn,
        "accounts",
        "currency",
        "VARCHAR(3) NOT NULL DEFAULT 'EUR'",
    )?;
    add_column_if_missing(conn, "accounts", "apy", "TEXT")?;
    add_column_if_missing(conn, "accounts", "deleted_at", "DATETIME")?;

    // assets
    add_column_if_missing(conn, "assets", "asset_subtype", "VARCHAR(24)")?;
    add_column_if_missing(conn, "assets", "apy", "TEXT")?;
    add_column_if_missing(conn, "assets", "deleted_at", "DATETIME")?;

    // operations
    add_column_if_missing(
        conn,
        "operations",
        "withholding_tax",
        "TEXT NOT NULL DEFAULT '0'",
    )?;
    add_column_if_missing(conn, "operations", "fx_rate_to_base", "TEXT")?;
    add_column_if_missing(conn, "operations", "split_ratio", "TEXT")?;
    add_column_if_missing(conn, "operations", "target_account_id", "INTEGER")?;
    add_column_if_missing(conn, "operations", "notes", "TEXT")?;

    // categories
    add_column_if_missing(conn, "categories", "parent_id", "INTEGER")?;
    add_column_if_missing(conn, "categories", "color", "VARCHAR(16)")?;
    add_column_if_missing(
        conn,
        "categories",
        "rollover_enabled",
        "BOOLEAN NOT NULL DEFAULT 0",
    )?;

    // transactions
    add_column_if_missing(conn, "transactions", "account_id", "INTEGER")?;
    add_column_if_missing(conn, "transactions", "transfer_pair_id", "INTEGER")?;
    add_column_if_missing(conn, "transactions", "original_amount", "TEXT")?;
    add_column_if_missing(conn, "transactions", "original_currency", "VARCHAR(3)")?;
    add_column_if_missing(conn, "transactions", "fx_rate", "TEXT")?;
    add_column_if_missing(conn, "transactions", "notes", "TEXT")?;
    add_column_if_missing(conn, "transactions", "deleted_at", "DATETIME")?;

    // recurring_transactions
    add_column_if_missing(
        conn,
        "recurring_transactions",
        "recurring_period",
        "VARCHAR(16)",
    )?;
    add_column_if_missing(
        conn,
        "recurring_transactions",
        "last_expected_amount",
        "TEXT",
    )?;
    add_column_if_missing(
        conn,
        "recurring_transactions",
        "price_change_alert",
        "BOOLEAN NOT NULL DEFAULT 1",
    )?;

    Ok(())
}

fn rebuild_net_worth_snapshots_if_needed(conn: &mut Connection) -> Result<()> {
    let table_sql: String = conn.query_row(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'net_worth_snapshots'",
        [],
        |r| r.get(0),
    )?;
    let normalized = table_sql
        .to_ascii_lowercase()
        .replace([' ', '\n', '\t'], "");
    if normalized.contains("unique(usuario_id,date,source)") {
        return Ok(());
    }

    let before_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM net_worth_snapshots", [], |r| r.get(0))?;

    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let tx = conn.transaction()?;
    tx.execute_batch(
        r#"
        CREATE TABLE net_worth_snapshots_v2 (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            date DATE NOT NULL,
            total_value FLOAT NOT NULL,
            manual_value FLOAT,
            source VARCHAR(16) NOT NULL,
            CONSTRAINT uq_snapshots_usuario_date_source UNIQUE (usuario_id, date, source),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        INSERT INTO net_worth_snapshots_v2 (id, usuario_id, date, total_value, manual_value, source)
        SELECT id, usuario_id, date, total_value, manual_value, source FROM net_worth_snapshots;
        DROP TABLE net_worth_snapshots;
        ALTER TABLE net_worth_snapshots_v2 RENAME TO net_worth_snapshots;
        CREATE INDEX IF NOT EXISTS ix_net_worth_snapshots_usuario_id ON net_worth_snapshots (usuario_id);
        "#,
    )?;
    let after_count: i64 =
        tx.query_row("SELECT COUNT(*) FROM net_worth_snapshots", [], |r| r.get(0))?;
    if before_count != after_count {
        return Err(MidasError::Migration(format!(
            "net_worth_snapshots row count mismatch: before={before_count}, after={after_count}"
        )));
    }
    tx.commit()?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(())
}

fn backfill_v2_defaults(conn: &Connection) -> Result<()> {
    // 1. Default `visible_modules` for users migrated from v1.
    let v1_modules_json = serde_json::to_string(&UserModules::v1_migrated_default())?;
    conn.execute(
        "UPDATE usuarios SET visible_modules = ?1 WHERE visible_modules IS NULL OR TRIM(visible_modules) = ''",
        [v1_modules_json],
    )?;

    // 2. Ensure at least one admin exists (lowest id).
    let admin_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM usuarios WHERE is_admin = 1",
        [],
        |r| r.get(0),
    )?;
    if admin_count == 0 {
        conn.execute(
            "UPDATE usuarios SET is_admin = 1 WHERE id = (SELECT MIN(id) FROM usuarios)",
            [],
        )?;
    }

    // 3. Auto-classify `assets.asset_subtype` where missing.
    let mut updates: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, asset_type, name FROM assets WHERE asset_subtype IS NULL OR TRIM(asset_subtype) = ''",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, asset_type, name) = row?;
            let subtype = AssetSubtype::classify_from_v1(&asset_type, &name);
            updates.push((id, subtype.as_str().to_string()));
        }
    }
    for (id, subtype) in updates {
        conn.execute(
            "UPDATE assets SET asset_subtype = ?1 WHERE id = ?2",
            rusqlite::params![subtype, id],
        )?;
    }

    // 4. Backfill `recurring_transactions.recurring_period`.
    let mut rec_updates: Vec<(i64, &'static str)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, interval_months FROM recurring_transactions WHERE recurring_period IS NULL OR TRIM(recurring_period) = ''",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i32>(1)?)))?;
        for row in rows {
            let (id, months) = row?;
            let period = crate::models::RecurringPeriod::from_interval_months(months);
            rec_updates.push((id, period.as_str()));
        }
    }
    for (id, period) in rec_updates {
        conn.execute(
            "UPDATE recurring_transactions SET recurring_period = ?1 WHERE id = ?2",
            rusqlite::params![period, id],
        )?;
    }

    Ok(())
}

fn create_v2_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS transaction_splits (
            id INTEGER NOT NULL PRIMARY KEY,
            transaction_id INTEGER NOT NULL,
            category_id INTEGER,
            amount TEXT NOT NULL,
            note TEXT,
            FOREIGN KEY(transaction_id) REFERENCES transactions (id) ON DELETE CASCADE,
            FOREIGN KEY(category_id) REFERENCES categories (id)
        );
        CREATE INDEX IF NOT EXISTS ix_transaction_splits_tx_id ON transaction_splits (transaction_id);

        CREATE TABLE IF NOT EXISTS tags (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(40) NOT NULL,
            color VARCHAR(16),
            CONSTRAINT uq_tags_usuario_name UNIQUE (usuario_id, name),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS transaction_tags (
            transaction_id INTEGER NOT NULL,
            tag_id INTEGER NOT NULL,
            PRIMARY KEY (transaction_id, tag_id),
            FOREIGN KEY(transaction_id) REFERENCES transactions (id) ON DELETE CASCADE,
            FOREIGN KEY(tag_id) REFERENCES tags (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS attachments (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            entity_type VARCHAR(24) NOT NULL,
            entity_id INTEGER NOT NULL,
            filename VARCHAR(255) NOT NULL,
            mime_type VARCHAR(80) NOT NULL,
            sha256 VARCHAR(64) NOT NULL,
            size_bytes INTEGER NOT NULL,
            storage_path TEXT NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS auto_rules (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(80) NOT NULL,
            pattern VARCHAR(160) NOT NULL,
            match_type VARCHAR(16) NOT NULL DEFAULT 'contains',
            category_id INTEGER,
            rename_to VARCHAR(160),
            tag_id INTEGER,
            priority INTEGER NOT NULL DEFAULT 100,
            active BOOLEAN NOT NULL DEFAULT 1,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE,
            FOREIGN KEY(category_id) REFERENCES categories (id),
            FOREIGN KEY(tag_id) REFERENCES tags (id)
        );
        CREATE INDEX IF NOT EXISTS ix_auto_rules_usuario_id ON auto_rules (usuario_id);

        CREATE TABLE IF NOT EXISTS budget_envelopes (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            category_id INTEGER NOT NULL,
            month VARCHAR(7) NOT NULL,
            assigned TEXT NOT NULL DEFAULT '0',
            carryover TEXT NOT NULL DEFAULT '0',
            CONSTRAINT uq_budget_envelopes_cat_month UNIQUE (usuario_id, category_id, month),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE,
            FOREIGN KEY(category_id) REFERENCES categories (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS savings_goals (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(120) NOT NULL,
            target_amount TEXT NOT NULL,
            current_amount TEXT NOT NULL DEFAULT '0',
            target_date DATE,
            color VARCHAR(16),
            account_id INTEGER,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE,
            FOREIGN KEY(account_id) REFERENCES accounts (id)
        );

        CREATE TABLE IF NOT EXISTS goal_contributions (
            id INTEGER NOT NULL PRIMARY KEY,
            goal_id INTEGER NOT NULL,
            date DATE NOT NULL,
            amount TEXT NOT NULL,
            note TEXT,
            FOREIGN KEY(goal_id) REFERENCES savings_goals (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS shared_groups (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(120) NOT NULL,
            currency VARCHAR(3) NOT NULL DEFAULT 'EUR',
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS shared_members (
            id INTEGER NOT NULL PRIMARY KEY,
            group_id INTEGER NOT NULL,
            name VARCHAR(80) NOT NULL,
            is_owner BOOLEAN NOT NULL DEFAULT 0,
            FOREIGN KEY(group_id) REFERENCES shared_groups (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS shared_expenses (
            id INTEGER NOT NULL PRIMARY KEY,
            group_id INTEGER NOT NULL,
            paid_by_member_id INTEGER NOT NULL,
            date DATE NOT NULL,
            description VARCHAR(255) NOT NULL,
            amount TEXT NOT NULL,
            split_mode VARCHAR(16) NOT NULL DEFAULT 'equal',
            category_id INTEGER,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(group_id) REFERENCES shared_groups (id) ON DELETE CASCADE,
            FOREIGN KEY(paid_by_member_id) REFERENCES shared_members (id),
            FOREIGN KEY(category_id) REFERENCES categories (id)
        );

        CREATE TABLE IF NOT EXISTS shared_expense_shares (
            id INTEGER NOT NULL PRIMARY KEY,
            expense_id INTEGER NOT NULL,
            member_id INTEGER NOT NULL,
            share_amount TEXT NOT NULL,
            FOREIGN KEY(expense_id) REFERENCES shared_expenses (id) ON DELETE CASCADE,
            FOREIGN KEY(member_id) REFERENCES shared_members (id)
        );

        CREATE TABLE IF NOT EXISTS shared_settlements (
            id INTEGER NOT NULL PRIMARY KEY,
            group_id INTEGER NOT NULL,
            from_member_id INTEGER NOT NULL,
            to_member_id INTEGER NOT NULL,
            date DATE NOT NULL,
            amount TEXT NOT NULL,
            note TEXT,
            FOREIGN KEY(group_id) REFERENCES shared_groups (id) ON DELETE CASCADE,
            FOREIGN KEY(from_member_id) REFERENCES shared_members (id),
            FOREIGN KEY(to_member_id) REFERENCES shared_members (id)
        );

        CREATE TABLE IF NOT EXISTS import_profiles (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            name VARCHAR(80) NOT NULL,
            delimiter VARCHAR(4) NOT NULL DEFAULT ';',
            date_format VARCHAR(16) NOT NULL DEFAULT 'auto',
            date_col VARCHAR(64) NOT NULL,
            amount_col VARCHAR(64) NOT NULL,
            desc_col VARCHAR(64) NOT NULL,
            currency_col VARCHAR(64),
            skip_rows INTEGER NOT NULL DEFAULT 0,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS app_settings (
            key VARCHAR(80) NOT NULL PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE IF NOT EXISTS telegram_link_codes (
            code VARCHAR(32) NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            expires_at DATETIME NOT NULL,
            used BOOLEAN NOT NULL DEFAULT 0,
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS alert_deliveries (
            id INTEGER NOT NULL PRIMARY KEY,
            alert_id INTEGER NOT NULL,
            channel VARCHAR(24) NOT NULL,
            delivered_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            status VARCHAR(16) NOT NULL,
            payload TEXT,
            FOREIGN KEY(alert_id) REFERENCES alertas (id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS sync_changelog (
            id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            device_id VARCHAR(64) NOT NULL,
            entity_type VARCHAR(32) NOT NULL,
            entity_id INTEGER NOT NULL,
            action VARCHAR(16) NOT NULL,
            payload_json TEXT NOT NULL,
            ts DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE INDEX IF NOT EXISTS ix_sync_changelog_ts ON sync_changelog (ts);

        CREATE TABLE IF NOT EXISTS asset_class_targets (
            id INTEGER NOT NULL PRIMARY KEY,
            usuario_id INTEGER NOT NULL,
            asset_subtype VARCHAR(24) NOT NULL,
            target_pct TEXT NOT NULL,
            CONSTRAINT uq_asset_class_targets_user_sub UNIQUE (usuario_id, asset_subtype),
            FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
        );
        "#,
    )?;
    Ok(())
}

fn migrate_category_keywords_to_rules(conn: &Connection) -> Result<()> {
    let mut users: Vec<i64> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT id FROM usuarios")?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        for r in rows {
            users.push(r?);
        }
    }

    for uid in users {
        let existing_rules: i64 = conn.query_row(
            "SELECT COUNT(*) FROM auto_rules WHERE usuario_id = ?1",
            [uid],
            |r| r.get(0),
        )?;
        if existing_rules > 0 {
            continue;
        }

        let mut cats: Vec<(i64, String, String)> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, name, keywords FROM categories WHERE usuario_id = ?1 AND keywords IS NOT NULL AND TRIM(keywords) != ''",
            )?;
            let rows = stmt.query_map([uid], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for r in rows {
                cats.push(r?);
            }
        }

        for (cat_id, cat_name, keywords) in cats {
            for kw in keywords.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let rule_name = format!("{cat_name}: {kw}");
                conn.execute(
                    "INSERT INTO auto_rules (usuario_id, name, pattern, match_type, category_id, priority, active)
                     VALUES (?1, ?2, ?3, 'contains', ?4, 100, 1)",
                    rusqlite::params![uid, rule_name, kw.to_ascii_lowercase(), cat_id],
                )?;
            }
        }
    }
    Ok(())
}

/// Collect aggregated row counts for all v1 and v2 tables (safe to log: no PII or amounts).
pub fn collect_table_counts(conn: &Connection) -> Result<Vec<(String, i64)>> {
    let mut counts = Vec::new();
    for table in V1_TABLES.iter().chain(V2_TABLES.iter()) {
        if table_exists(conn, table)? {
            let count: i64 =
                conn.query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |r| {
                    r.get(0)
                })?;
            counts.push(((*table).to_string(), count));
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{open_db, open_in_memory};
    use tempfile::tempdir;

    #[test]
    fn empty_db_migrates_idempotently() {
        let mut conn = open_in_memory().unwrap();
        let r1 = migrate(&mut conn, None).unwrap();
        assert!(r1.integrity_ok);
        assert_eq!(r1.schema_version, V2_SCHEMA_VERSION);
        assert_eq!(r1.table_counts.len(), V1_TABLES.len() + V2_TABLES.len());

        let r2 = migrate(&mut conn, None).unwrap();
        assert!(r2.integrity_ok);
        assert_eq!(r2.previous_version.as_deref(), Some(V2_SCHEMA_VERSION));
    }

    #[test]
    fn v1_db_migrates_preserving_rows_and_creates_backup() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("v1.db");
        let backups_dir = dir.path().join("backups");

        {
            let conn = open_db(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE alembic_version (version_num VARCHAR(32) NOT NULL PRIMARY KEY);
                INSERT INTO alembic_version VALUES ('b5f2d8c41a97');
                CREATE TABLE usuarios (
                    id INTEGER PRIMARY KEY,
                    nombre VARCHAR(40) NOT NULL UNIQUE,
                    password_hash VARCHAR(255),
                    created_at DATETIME NOT NULL
                );
                INSERT INTO usuarios VALUES (1, 'demo_u', NULL, '2026-01-01 00:00:00');
                CREATE TABLE categories (
                    id INTEGER PRIMARY KEY,
                    usuario_id INTEGER NOT NULL,
                    name VARCHAR(60) NOT NULL,
                    keywords TEXT NOT NULL,
                    budget_limit NUMERIC(12, 2)
                );
                INSERT INTO categories VALUES (10, 1, 'Food', 'super,market', 300);
                CREATE TABLE net_worth_snapshots (
                    id INTEGER PRIMARY KEY,
                    usuario_id INTEGER NOT NULL,
                    date DATE NOT NULL,
                    total_value FLOAT NOT NULL,
                    manual_value FLOAT,
                    source VARCHAR(6) NOT NULL,
                    CONSTRAINT uq_snapshots_usuario_date UNIQUE (usuario_id, date)
                );
                INSERT INTO net_worth_snapshots VALUES (1, 1, '2026-01-01', 1000.0, NULL, 'auto');
                "#,
            )
            .unwrap();
        }

        let mut conn = open_db(&db_path).unwrap();
        let report = migrate(&mut conn, Some(&backups_dir)).unwrap();
        assert!(report.integrity_ok);
        assert!(report.backup_created.is_some());
        assert!(backups_dir.join("finance-pre-v2.db").exists());

        // Verify UNIQUE(usuario_id, date, source) now allows same date with different source.
        conn.execute(
            "INSERT INTO net_worth_snapshots (usuario_id, date, total_value, manual_value, source) VALUES (1, '2026-01-01', 1050.0, NULL, 'manual')",
            [],
        )
        .unwrap();

        let snap_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM net_worth_snapshots", [], |r| r.get(0))
            .unwrap();
        assert_eq!(snap_count, 2);

        let rules_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM auto_rules", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rules_count, 2);

        let is_admin: i64 = conn
            .query_row("SELECT is_admin FROM usuarios WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(is_admin, 1);
    }
}
