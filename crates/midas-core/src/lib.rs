//! `midas-core`: Domain models, persistence, migrations, financial engines,
//! importers, and utilities for Midas v2.0.

use thiserror::Error;

pub mod auth;
pub mod backup;
pub mod budgets;
pub mod cashflow;
pub mod config;
pub mod db;
pub mod decimal_ext;
pub mod demo;
pub mod fire;
pub mod fiscal;
pub mod history;
pub mod importers;
pub mod market_data;
pub mod migrations;
pub mod models;
pub mod performance;
pub mod portfolio;
pub mod recurring;
pub mod rules;
pub mod splitwise;
pub mod ssrf;
pub mod sync;
pub mod transfers;
pub mod updater;
pub mod voice_parser;

/// Unified error type for `midas-core`.
#[derive(Debug, Error)]
pub enum MidasError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("csv error: {0}")]
    Csv(#[from] csv::Error),

    #[error("decimal parse error: {0}")]
    DecimalParse(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error("authentication error: {0}")]
    Auth(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("migration error: {0}")]
    Migration(String),

    #[error("import error: {0}")]
    Import(String),

    #[error("crypto error: {0}")]
    Crypto(String),

    #[error("security error: {0}")]
    Security(String),

    #[error("http error: {0}")]
    Http(String),

    #[error("rate limited: retry after {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },
}

pub type Result<T> = std::result::Result<T, MidasError>;
