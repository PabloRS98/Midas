use rusqlite::{Connection, params};

use crate::Result;
use crate::models::{AssetSubtype, UserModules};

/// Seed a 100% fictional Demo user/dataset into `conn` (zero real personal data).
/// Idempotent: calling it multiple times returns the same `usuario_id` without duplicating rows.
/// Explicitly populates `created_at` with `CURRENT_TIMESTAMP` for compatibility with
/// v1-migrated SQLite databases where `created_at DATETIME NOT NULL` has no `DEFAULT`.
pub fn seed_demo_dataset(conn: &Connection) -> Result<i64> {
    let modules_json = serde_json::to_string(&UserModules::full())?;
    conn.execute(
        "INSERT OR IGNORE INTO usuarios (nombre, is_admin, lang, tema, visible_modules, onboarding_done, created_at)
         VALUES ('demo', 0, 'es', 'midnight-blue', ?1, 1, CURRENT_TIMESTAMP)",
        [modules_json],
    )?;
    let uid: i64 = conn.query_row("SELECT id FROM usuarios WHERE nombre = 'demo'", [], |r| {
        r.get(0)
    })?;

    // 1. Accounts (4 fictional accounts)
    let accounts = [
        (
            "Cuenta Corriente Demo",
            "banco",
            "auto",
            "4250.00",
            "EUR",
            None,
        ),
        (
            "Cuenta Remunerada Demo",
            "banco",
            "manual",
            "15000.00",
            "EUR",
            Some("3.20"),
        ),
        ("Bróker Demo", "broker", "manual", "0", "EUR", None),
        ("Exchange Demo", "crypto", "manual", "0", "EUR", None),
    ];
    for (name, kind, balance_mode, initial_balance, currency, apy) in accounts {
        conn.execute(
            "INSERT OR IGNORE INTO accounts (usuario_id, name, kind, balance_mode, initial_balance, currency, apy, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, CURRENT_TIMESTAMP)",
            params![uid, name, kind, balance_mode, initial_balance, currency, apy],
        )?;
    }

    let checking_id = account_id_by_name(conn, uid, "Cuenta Corriente Demo")?;
    let savings_id = account_id_by_name(conn, uid, "Cuenta Remunerada Demo")?;
    let broker_id = account_id_by_name(conn, uid, "Bróker Demo")?;
    let exchange_id = account_id_by_name(conn, uid, "Exchange Demo")?;

    // 2. Assets (7 fictional assets including cash & liability)
    struct DemoAsset<'a> {
        name: &'a str,
        asset_type: &'a str,
        subtype: AssetSubtype,
        ticker: &'a str,
        qty: Option<f64>,
        current_price: Option<f64>,
        previous_close: Option<f64>,
        manual_value: Option<f64>,
        region: &'a str,
        sector: &'a str,
        account_id: i64,
    }

    let demo_assets = [
        DemoAsset {
            name: "ETF Global Demo",
            asset_type: "etf",
            subtype: AssetSubtype::Etf,
            ticker: "DEMO.GLB",
            qty: Some(85.0),
            current_price: Some(108.40),
            previous_close: Some(107.60),
            manual_value: None,
            region: "Global",
            sector: "Diversificado",
            account_id: broker_id,
        },
        DemoAsset {
            name: "ETF S&P 500 Demo",
            asset_type: "etf",
            subtype: AssetSubtype::Etf,
            ticker: "DEMO.SPX",
            qty: Some(40.0),
            current_price: Some(96.25),
            previous_close: Some(95.40),
            manual_value: None,
            region: "Norteamérica",
            sector: "Diversificado",
            account_id: broker_id,
        },
        DemoAsset {
            name: "Acción Tech Demo",
            asset_type: "stock",
            subtype: AssetSubtype::Accion,
            ticker: "DEMO.TCH",
            qty: Some(18.0),
            current_price: Some(215.50),
            previous_close: Some(212.10),
            manual_value: None,
            region: "Norteamérica",
            sector: "Tecnología",
            account_id: broker_id,
        },
        DemoAsset {
            name: "Acción Dividendo Demo",
            asset_type: "stock",
            subtype: AssetSubtype::Accion,
            ticker: "DEMO.DIV",
            qty: Some(60.0),
            current_price: Some(44.80),
            previous_close: Some(44.30),
            manual_value: None,
            region: "Europa",
            sector: "Energía",
            account_id: broker_id,
        },
        DemoAsset {
            name: "Bitcoin Demo",
            asset_type: "crypto",
            subtype: AssetSubtype::Cripto,
            ticker: "DEMO.BTC",
            qty: Some(0.08),
            current_price: Some(64200.00),
            previous_close: Some(63100.00),
            manual_value: None,
            region: "Global",
            sector: "Criptoactivos",
            account_id: exchange_id,
        },
        DemoAsset {
            name: "Cuenta Ahorro Demo",
            asset_type: "cash",
            subtype: AssetSubtype::CuentaRemunerada,
            ticker: "DEMO.CSH",
            qty: None,
            current_price: Some(1.0),
            previous_close: Some(1.0),
            manual_value: Some(15000.00),
            region: "Europa",
            sector: "Liquidez",
            account_id: savings_id,
        },
        DemoAsset {
            name: "Hipoteca Demo",
            asset_type: "debt",
            subtype: AssetSubtype::PasivoDeuda,
            ticker: "DEMO.HIP",
            qty: None,
            current_price: Some(1.0),
            previous_close: Some(1.0),
            manual_value: Some(-18500.00),
            region: "Europa",
            sector: "Pasivos",
            account_id: checking_id,
        },
    ];

    for a in &demo_assets {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets WHERE usuario_id = ?1 AND ticker = ?2",
            params![uid, a.ticker],
            |r| r.get(0),
        )?;
        if exists == 0 {
            conn.execute(
                "INSERT INTO assets (
                    usuario_id, name, asset_type, asset_subtype, currency, ticker,
                    region, sector, quantity, current_price, previous_close, manual_value,
                    account_id, created_at
                ) VALUES (?1, ?2, ?3, ?4, 'EUR', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, CURRENT_TIMESTAMP)",
                params![
                    uid,
                    a.name,
                    a.asset_type,
                    a.subtype.as_str(),
                    a.ticker,
                    a.region,
                    a.sector,
                    a.qty,
                    a.current_price,
                    a.previous_close,
                    a.manual_value,
                    a.account_id
                ],
            )?;
        }
    }

    let glb_id = asset_id_by_ticker(conn, uid, "DEMO.GLB")?;
    let spx_id = asset_id_by_ticker(conn, uid, "DEMO.SPX")?;
    let tch_id = asset_id_by_ticker(conn, uid, "DEMO.TCH")?;
    let div_id = asset_id_by_ticker(conn, uid, "DEMO.DIV")?;
    let btc_id = asset_id_by_ticker(conn, uid, "DEMO.BTC")?;
    let csh_id = asset_id_by_ticker(conn, uid, "DEMO.CSH")?;

    // 3. Operations (compra, venta, dividendo, interes) with unique import_hash for idempotency
    let ops = [
        (
            glb_id,
            broker_id,
            "compra",
            "2025-07-15",
            50.0,
            95.00,
            2.50,
            "demo-op-01",
            "Aportación inicial ETF Global",
        ),
        (
            glb_id,
            broker_id,
            "compra",
            "2025-10-15",
            35.0,
            101.20,
            2.50,
            "demo-op-02",
            "Aportación periódica ETF Global",
        ),
        (
            spx_id,
            broker_id,
            "compra",
            "2025-08-05",
            40.0,
            88.50,
            2.00,
            "demo-op-03",
            "Entrada ETF S&P 500",
        ),
        (
            tch_id,
            broker_id,
            "compra",
            "2025-06-10",
            22.0,
            182.00,
            3.00,
            "demo-op-04",
            "Compra inicial Acción Tech",
        ),
        (
            tch_id,
            broker_id,
            "venta",
            "2025-11-20",
            4.0,
            208.50,
            3.00,
            "demo-op-05",
            "Rebalanceo parcial con plusvalía FIFO",
        ),
        (
            div_id,
            broker_id,
            "compra",
            "2025-05-20",
            60.0,
            41.00,
            2.00,
            "demo-op-06",
            "Compra Acción Dividendo",
        ),
        (
            div_id,
            broker_id,
            "dividendo",
            "2025-12-01",
            60.0,
            0.85,
            0.0,
            "demo-op-07",
            "Dividendo trimestral Demo",
        ),
        (
            div_id,
            broker_id,
            "dividendo",
            "2025-09-01",
            60.0,
            0.80,
            0.0,
            "demo-op-08",
            "Dividendo trimestral Demo",
        ),
        (
            btc_id,
            exchange_id,
            "compra",
            "2025-09-12",
            0.08,
            56500.00,
            12.00,
            "demo-op-09",
            "Compra fraccionada Bitcoin Demo",
        ),
        (
            csh_id,
            savings_id,
            "interes",
            "2025-12-01",
            1.0,
            38.40,
            0.0,
            "demo-op-10",
            "Interés mensual cuenta remunerada",
        ),
    ];

    for (asset_id, account_id, op_type, date, qty, unit_price, fee, import_hash, notes) in ops {
        conn.execute(
            "INSERT OR IGNORE INTO operations (
                asset_id, account_id, type, date, quantity, unit_price, fee,
                status, source, import_hash, notes, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'confirmed', 'demo', ?8, ?9, CURRENT_TIMESTAMP)",
            params![
                asset_id,
                account_id,
                op_type,
                date,
                qty,
                unit_price,
                fee,
                import_hash,
                notes
            ],
        )?;
    }

    // 4. Net worth snapshots (6 monthly auto snapshots)
    let snapshots = [
        ("2025-07-01", 16200.00),
        ("2025-08-01", 17450.00),
        ("2025-09-01", 18900.00),
        ("2025-10-01", 19650.00),
        ("2025-11-01", 20880.00),
        ("2025-12-01", 22192.00),
    ];
    for (date, total_value) in snapshots {
        conn.execute(
            "INSERT OR IGNORE INTO net_worth_snapshots (usuario_id, date, total_value, source)
             VALUES (?1, ?2, ?3, 'auto')",
            params![uid, date, total_value],
        )?;
    }

    // 5. Categories (6 categories with budget limits)
    let categories = [
        ("Supermercado", "super,mercado,compra", 420.00, "#22c55e"),
        ("Vivienda", "alquiler,hipoteca,comunidad", 900.00, "#3b82f6"),
        ("Suministros", "luz,agua,fibra,gas", 180.00, "#eab308"),
        ("Ocio", "cine,restaurante,cafe,viaje", 250.00, "#a855f7"),
        ("Salud y Deporte", "gimnasio,farmacia", 90.00, "#ef4444"),
        ("Ingresos", "nomina,salario,dividendo", 0.00, "#10b981"),
    ];
    for (name, keywords, budget_limit, color) in categories {
        conn.execute(
            "INSERT OR IGNORE INTO categories (usuario_id, name, keywords, budget_limit, color)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![uid, name, keywords, budget_limit, color],
        )?;
    }

    let cat_super = category_id_by_name(conn, uid, "Supermercado")?;
    let cat_viv = category_id_by_name(conn, uid, "Vivienda")?;
    let cat_sum = category_id_by_name(conn, uid, "Suministros")?;
    let cat_ocio = category_id_by_name(conn, uid, "Ocio")?;
    let cat_salud = category_id_by_name(conn, uid, "Salud y Deporte")?;
    let cat_ing = category_id_by_name(conn, uid, "Ingresos")?;

    // 6. Transactions (12 transactions across recent months, income & expenses)
    let txs: [(&str, &str, i64, f64, &str); 12] = [
        (
            "2025-10-01",
            "income",
            cat_ing,
            2650.00,
            "Nómina Demo Octubre",
        ),
        (
            "2025-10-03",
            "expense",
            cat_viv,
            850.00,
            "Alquiler Demo Octubre",
        ),
        (
            "2025-10-12",
            "expense",
            cat_super,
            365.40,
            "Supermercado Demo",
        ),
        ("2025-10-18", "expense", cat_sum, 42.00, "Fibra Demo"),
        (
            "2025-11-01",
            "income",
            cat_ing,
            2650.00,
            "Nómina Demo Noviembre",
        ),
        (
            "2025-11-03",
            "expense",
            cat_viv,
            850.00,
            "Alquiler Demo Noviembre",
        ),
        ("2025-11-11", "expense", cat_salud, 39.90, "Gimnasio Demo"),
        (
            "2025-11-22",
            "expense",
            cat_ocio,
            128.50,
            "Cena con amigos Demo",
        ),
        (
            "2025-12-01",
            "income",
            cat_ing,
            2650.00,
            "Nómina Demo Diciembre",
        ),
        (
            "2025-12-03",
            "expense",
            cat_viv,
            850.00,
            "Alquiler Demo Diciembre",
        ),
        (
            "2025-12-09",
            "expense",
            cat_super,
            194.20,
            "Compra semanal Demo",
        ),
        ("2025-12-15", "expense", cat_sum, 96.30, "Factura luz Demo"),
    ];
    for (date, tx_type, category_id, amount, description) in txs {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM transactions WHERE usuario_id = ?1 AND date = ?2 AND description = ?3",
            params![uid, date, description],
            |r| r.get(0),
        )?;
        if exists == 0 {
            conn.execute(
                "INSERT INTO transactions (
                    usuario_id, date, type, category_id, amount, description,
                    status, source, account_id, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'confirmed', 'demo', ?7, CURRENT_TIMESTAMP)",
                params![
                    uid,
                    date,
                    tx_type,
                    category_id,
                    amount,
                    description,
                    checking_id
                ],
            )?;
        }
    }

    // 7. Recurring rules (4 rules: Alquiler, Nómina, Fibra, Gimnasio)
    let recurring: [(&str, &str, f64, i64, i32, &str); 4] = [
        ("Alquiler", "expense", 850.00, cat_viv, 3, "2025-01-03"),
        ("Nómina", "income", 2650.00, cat_ing, 1, "2025-01-01"),
        ("Fibra", "expense", 42.00, cat_sum, 18, "2025-01-18"),
        ("Gimnasio", "expense", 39.90, cat_salud, 11, "2025-01-11"),
    ];
    for (name, tx_type, amount, category_id, day_of_month, start_date) in recurring {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM recurring_transactions WHERE usuario_id = ?1 AND name = ?2",
            params![uid, name],
            |r| r.get(0),
        )?;
        if exists == 0 {
            conn.execute(
                "INSERT INTO recurring_transactions (
                    usuario_id, name, type, amount, currency, category_id,
                    interval_months, recurring_period, day_of_month, start_date, active, created_at
                ) VALUES (?1, ?2, ?3, ?4, 'EUR', ?5, 1, 'monthly', ?6, ?7, 1, CURRENT_TIMESTAMP)",
                params![
                    uid,
                    name,
                    tx_type,
                    amount,
                    category_id,
                    day_of_month,
                    start_date
                ],
            )?;
        }
    }

    // 8. Savings goals (2 goals)
    let goals = [
        (
            "Fondo de Emergencia",
            "18000.00",
            "15000.00",
            "2027-06-30",
            "#10b981",
        ),
        ("Viaje Demo", "3000.00", "1250.00", "2027-08-15", "#3b82f6"),
    ];
    for (name, target_amount, current_amount, target_date, color) in goals {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM savings_goals WHERE usuario_id = ?1 AND name = ?2",
            params![uid, name],
            |r| r.get(0),
        )?;
        if exists == 0 {
            conn.execute(
                "INSERT INTO savings_goals (
                    usuario_id, name, target_amount, current_amount, target_date, color, account_id, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, CURRENT_TIMESTAMP)",
                params![uid, name, target_amount, current_amount, target_date, color, savings_id],
            )?;
        }
    }

    // 9. Shared group (1 group with members and expenses)
    let group_id: i64 = match conn.query_row(
        "SELECT id FROM shared_groups WHERE usuario_id = ?1 AND name = 'Escapada Demo'",
        [uid],
        |r| r.get(0),
    ) {
        Ok(id) => id,
        Err(_) => {
            conn.execute(
                "INSERT INTO shared_groups (usuario_id, name, currency, created_at)
                 VALUES (?1, 'Escapada Demo', 'EUR', CURRENT_TIMESTAMP)",
                [uid],
            )?;
            conn.last_insert_rowid()
        }
    };

    let members = [("Demo", 1), ("Alex", 0), ("Sofía", 0)];
    let mut member_ids = Vec::with_capacity(members.len());
    for (mname, is_owner) in members {
        let mid: i64 = match conn.query_row(
            "SELECT id FROM shared_members WHERE group_id = ?1 AND name = ?2",
            params![group_id, mname],
            |r| r.get(0),
        ) {
            Ok(id) => id,
            Err(_) => {
                conn.execute(
                    "INSERT INTO shared_members (group_id, name, is_owner)
                     VALUES (?1, ?2, ?3)",
                    params![group_id, mname, is_owner],
                )?;
                conn.last_insert_rowid()
            }
        };
        member_ids.push(mid);
    }

    let owner_id = member_ids[0];
    let alex_id = member_ids[1];
    let shared_expenses = [
        (
            owner_id,
            "2025-11-15",
            "Alojamiento rural Demo",
            "360.00",
            "120.00",
        ),
        (
            alex_id,
            "2025-11-16",
            "Gasolina y peajes Demo",
            "90.00",
            "30.00",
        ),
        (
            owner_id,
            "2025-11-16",
            "Cena compartida Demo",
            "120.00",
            "40.00",
        ),
    ];
    for (paid_by, date, description, amount, per_share) in shared_expenses {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM shared_expenses WHERE group_id = ?1 AND description = ?2",
            params![group_id, description],
            |r| r.get(0),
        )?;
        if exists == 0 {
            conn.execute(
                "INSERT INTO shared_expenses (
                    group_id, paid_by_member_id, date, description, amount, split_mode, category_id, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, 'equal', ?6, CURRENT_TIMESTAMP)",
                params![group_id, paid_by, date, description, amount, cat_ocio],
            )?;
            let expense_id = conn.last_insert_rowid();
            for &mid in &member_ids {
                conn.execute(
                    "INSERT INTO shared_expense_shares (expense_id, member_id, share_amount)
                     VALUES (?1, ?2, ?3)",
                    params![expense_id, mid, per_share],
                )?;
            }
        }
    }

    Ok(uid)
}

fn account_id_by_name(conn: &Connection, uid: i64, name: &str) -> Result<i64> {
    let id: i64 = conn.query_row(
        "SELECT id FROM accounts WHERE usuario_id = ?1 AND name = ?2",
        params![uid, name],
        |r| r.get(0),
    )?;
    Ok(id)
}

fn asset_id_by_ticker(conn: &Connection, uid: i64, ticker: &str) -> Result<i64> {
    let id: i64 = conn.query_row(
        "SELECT id FROM assets WHERE usuario_id = ?1 AND ticker = ?2",
        params![uid, ticker],
        |r| r.get(0),
    )?;
    Ok(id)
}

fn category_id_by_name(conn: &Connection, uid: i64, name: &str) -> Result<i64> {
    let id: i64 = conn.query_row(
        "SELECT id FROM categories WHERE usuario_id = ?1 AND name = ?2",
        params![uid, name],
        |r| r.get(0),
    )?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;
    use crate::migrations::migrate;

    fn count_where(conn: &Connection, sql: &str, uid: i64) -> i64 {
        conn.query_row(sql, [uid], |r| r.get(0)).unwrap()
    }

    #[test]
    fn seeds_fictional_demo_dataset_idempotently() {
        let mut conn = open_in_memory().unwrap();
        migrate(&mut conn, None).unwrap();
        let uid1 = seed_demo_dataset(&conn).unwrap();
        let uid2 = seed_demo_dataset(&conn).unwrap();
        assert_eq!(uid1, uid2);

        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM accounts WHERE usuario_id = ?1",
                uid1
            ),
            4
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM assets WHERE usuario_id = ?1",
                uid1
            ),
            7
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM operations o JOIN assets a ON a.id = o.asset_id WHERE a.usuario_id = ?1",
                uid1
            ),
            10
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM net_worth_snapshots WHERE usuario_id = ?1",
                uid1
            ),
            6
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM categories WHERE usuario_id = ?1",
                uid1
            ),
            6
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM transactions WHERE usuario_id = ?1",
                uid1
            ),
            12
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM recurring_transactions WHERE usuario_id = ?1",
                uid1
            ),
            4
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM savings_goals WHERE usuario_id = ?1",
                uid1
            ),
            2
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM shared_groups WHERE usuario_id = ?1",
                uid1
            ),
            1
        );
    }

    #[test]
    fn seeds_demo_on_v1_schema_without_created_at_defaults() {
        let mut conn = open_in_memory().unwrap();
        // Simulate a v1 SQLite database where `created_at DATETIME NOT NULL` has NO DEFAULT.
        conn.execute_batch(
            r#"
            CREATE TABLE alembic_version (
                version_num VARCHAR(32) NOT NULL PRIMARY KEY
            );
            INSERT INTO alembic_version (version_num) VALUES ('v1_legacy');

            CREATE TABLE usuarios (
                id INTEGER NOT NULL PRIMARY KEY,
                nombre VARCHAR(40) NOT NULL UNIQUE,
                password_hash VARCHAR(255),
                created_at DATETIME NOT NULL
            );

            CREATE TABLE accounts (
                id INTEGER NOT NULL PRIMARY KEY,
                usuario_id INTEGER NOT NULL,
                name VARCHAR(80) NOT NULL,
                kind VARCHAR(8) NOT NULL DEFAULT 'banco',
                created_at DATETIME NOT NULL,
                CONSTRAINT uq_accounts_usuario_name UNIQUE (usuario_id, name),
                FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
            );

            CREATE TABLE assets (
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
                created_at DATETIME NOT NULL,
                FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE,
                FOREIGN KEY(account_id) REFERENCES accounts (id)
            );

            CREATE TABLE operations (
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
                created_at DATETIME NOT NULL,
                FOREIGN KEY(asset_id) REFERENCES assets (id),
                FOREIGN KEY(account_id) REFERENCES accounts (id)
            );
            CREATE UNIQUE INDEX uq_operations_import_hash_asset ON operations (import_hash, asset_id);

            CREATE TABLE categories (
                id INTEGER NOT NULL PRIMARY KEY,
                usuario_id INTEGER NOT NULL,
                name VARCHAR(60) NOT NULL,
                keywords TEXT NOT NULL DEFAULT '',
                budget_limit NUMERIC(12, 2),
                CONSTRAINT uq_categories_usuario_name UNIQUE (usuario_id, name),
                FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
            );

            CREATE TABLE transactions (
                id INTEGER NOT NULL PRIMARY KEY,
                usuario_id INTEGER NOT NULL,
                date DATE NOT NULL,
                type VARCHAR(12) NOT NULL,
                category_id INTEGER,
                amount NUMERIC(12, 2) NOT NULL,
                description VARCHAR(255) NOT NULL DEFAULT '',
                status VARCHAR(10) NOT NULL DEFAULT 'confirmed',
                source VARCHAR(20) NOT NULL DEFAULT 'manual',
                created_at DATETIME NOT NULL,
                FOREIGN KEY(category_id) REFERENCES categories (id),
                FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
            );

            CREATE TABLE recurring_transactions (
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
                created_at DATETIME NOT NULL,
                FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE,
                FOREIGN KEY(category_id) REFERENCES categories (id)
            );

            CREATE TABLE benchmarks (
                id INTEGER NOT NULL PRIMARY KEY,
                usuario_id INTEGER NOT NULL,
                clave VARCHAR(40) NOT NULL,
                label VARCHAR(60) NOT NULL,
                symbol VARCHAR(40) NOT NULL,
                created_at DATETIME NOT NULL,
                CONSTRAINT uq_benchmarks_usuario_clave UNIQUE (usuario_id, clave),
                CONSTRAINT uq_benchmarks_usuario_symbol UNIQUE (usuario_id, symbol),
                FOREIGN KEY(usuario_id) REFERENCES usuarios (id) ON DELETE CASCADE
            );
            "#,
        )
        .unwrap();

        migrate(&mut conn, None).unwrap();

        let uid1 = seed_demo_dataset(&conn).unwrap();
        let uid2 = seed_demo_dataset(&conn).unwrap();
        assert_eq!(uid1, uid2);

        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM accounts WHERE usuario_id = ?1",
                uid1
            ),
            4
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM assets WHERE usuario_id = ?1",
                uid1
            ),
            7
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM operations o JOIN assets a ON a.id = o.asset_id WHERE a.usuario_id = ?1",
                uid1
            ),
            10
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM net_worth_snapshots WHERE usuario_id = ?1",
                uid1
            ),
            6
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM categories WHERE usuario_id = ?1",
                uid1
            ),
            6
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM transactions WHERE usuario_id = ?1",
                uid1
            ),
            12
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM recurring_transactions WHERE usuario_id = ?1",
                uid1
            ),
            4
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM savings_goals WHERE usuario_id = ?1",
                uid1
            ),
            2
        );
        assert_eq!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM shared_groups WHERE usuario_id = ?1",
                uid1
            ),
            1
        );
        assert!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM shared_members m JOIN shared_groups g ON g.id = m.group_id WHERE g.usuario_id = ?1",
                uid1
            ) == 3
        );
        assert!(
            count_where(
                &conn,
                "SELECT COUNT(*) FROM shared_expenses e JOIN shared_groups g ON g.id = e.group_id WHERE g.usuario_id = ?1",
                uid1
            ) == 3
        );
    }
}
