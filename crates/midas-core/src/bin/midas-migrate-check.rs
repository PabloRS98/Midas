use std::path::PathBuf;
use std::process::ExitCode;

use midas_core::db::open_db;
use midas_core::migrations::migrate;

/// CLI helper that opens and migrates a SQLite DB, runs `PRAGMA integrity_check`,
/// and prints ONLY aggregated table row counts + schema version (no PII, tickers, or amounts).
fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(db_arg) = args.next() else {
        eprintln!("Usage: midas-migrate-check <sqlite-db-path> [backups-dir]");
        return ExitCode::FAILURE;
    };
    let db_path = PathBuf::from(db_arg);
    let backups_dir = args.next().map(PathBuf::from).or_else(|| {
        db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join("backups"))
            .or_else(|| Some(PathBuf::from("backups")))
    });

    let mut conn = match open_db(&db_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ERROR opening database: {e}");
            return ExitCode::FAILURE;
        }
    };

    match migrate(&mut conn, backups_dir.as_deref()) {
        Ok(report) => {
            println!("schema_version: {}", report.schema_version);
            println!(
                "previous_version: {}",
                report.previous_version.as_deref().unwrap_or("none")
            );
            println!(
                "integrity_check: {}",
                if report.integrity_ok { "ok" } else { "failed" }
            );
            if let Some(b) = report.backup_created {
                println!("backup_created: {b}");
            }
            println!("table_row_counts:");
            for (table, count) in report.table_counts {
                println!("  {table}: {count}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ERROR migrating database: {e}");
            ExitCode::FAILURE
        }
    }
}
